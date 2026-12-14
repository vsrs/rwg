//! Bounded cache of native image uploads per render target (ADR-0334).
use crate::{DecodedImage, ImageHandle};
use std::collections::HashMap;
use std::sync::{Arc, Weak};

struct Upload<T> {
    source: Weak<DecodedImage>,
    value: T,
    cost: usize,
    used: u64,
}

pub struct ImageUploads<T> {
    entries: HashMap<usize, Upload<T>>,
    bytes: usize,
    clock: u64,
}

impl<T> Default for ImageUploads<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            clock: 0,
        }
    }
}

impl<T> ImageUploads<T> {
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&mut self, image: &ImageHandle) -> Option<&T> {
        // A weak reference prevents address reuse while the entry exists.
        let entry = self.entries.get_mut(&(Arc::as_ptr(&image.0) as usize))?;
        if entry.source.as_ptr() != Arc::as_ptr(&image.0) {
            return None;
        }
        self.clock += 1;
        entry.used = self.clock;
        Some(&entry.value)
    }

    pub fn insert(&mut self, image: &ImageHandle, value: T) {
        self.cache(image, value, 64 << 20);
    }

    fn cache(&mut self, image: &ImageHandle, value: T, budget: usize) {
        let cost = image.0.rgba.len();
        if cost > budget {
            return;
        }
        let key = Arc::as_ptr(&image.0) as usize;
        if let Some(old) = self.entries.remove(&key) {
            self.bytes -= old.cost;
        }
        if self.entries.len() >= 256 || self.bytes + cost > budget {
            self.entries.retain(|_, entry| {
                if entry.source.strong_count() > 0 {
                    return true;
                }
                self.bytes -= entry.cost;
                false
            });
            while self.entries.len() >= 256 || self.bytes + cost > budget {
                let Some((&oldest, _)) = self.entries.iter().min_by_key(|(_, e)| e.used) else {
                    break;
                };
                self.bytes -= self.entries.remove(&oldest).unwrap().cost;
            }
        }
        self.clock += 1;
        self.entries.insert(
            key,
            Upload {
                source: Arc::downgrade(&image.0),
                value,
                cost,
                used: self.clock,
            },
        );
        self.bytes += cost;
    }
}

#[test]
fn keep_recent_uploads_and_evict_dead_sources_first() {
    let image = || {
        ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        }))
    };
    let (a, b, c) = (image(), image(), image());
    let mut uploads = ImageUploads::default();
    uploads.cache(&a, 1, 8);
    uploads.cache(&b, 2, 8);
    assert_eq!(uploads.get(&a), Some(&1));
    uploads.cache(&c, 3, 8);
    assert!(uploads.get(&b).is_none());
    drop(c);
    uploads.cache(&b, 4, 8);
    assert_eq!(uploads.get(&a), Some(&1));
    assert_eq!(uploads.bytes, 8);
}

#[test]
fn reject_mismatched_identity_even_under_a_reused_key() {
    let image = || {
        ImageHandle(Arc::new(DecodedImage {
            width: 1,
            height: 1,
            rgba: vec![0; 4],
        }))
    };
    let mut uploads = ImageUploads::default();
    let first = image();
    uploads.insert(&first, 1);
    let stale = uploads
        .entries
        .remove(&(Arc::as_ptr(&first.0) as usize))
        .unwrap();
    drop(first);
    let next = image();
    uploads.entries.insert(Arc::as_ptr(&next.0) as usize, stale);
    assert!(uploads.get(&next).is_none());
}
