//! A dense style column while building, interned only when the arena is kept.
//! Full equality decides sharing; the bounded fingerprint buckets only narrow
//! the search. No hashing or reference counting is paid by a transient build.

use std::collections::HashMap;

use smallvec::SmallVec;
use taffy::{CompactLength, Style};

#[derive(Default)]
pub(super) struct Styles {
    values: Vec<Style>,
    shared: Option<Shared>,
}

#[derive(Default)]
struct Shared {
    by_key: HashMap<u64, SmallVec<[usize; 2]>>,
    refs: Vec<usize>,
    free: Vec<usize>,
}

// Styles that differ only in fields outside the fingerprint must not turn a
// document with many unique styles into an unbounded quadratic search.
const MAX_BUCKET: usize = 16;

impl Styles {
    pub(super) fn reserve(&mut self, count: usize) {
        self.values.reserve_exact(count);
    }

    pub(super) fn get(&self, id: usize) -> &Style {
        &self.values[id]
    }

    pub(super) fn insert(&mut self, value: Style) -> usize {
        let Some(shared) = &mut self.shared else {
            super::reserve_one(&mut self.values);
            let id = self.values.len();
            self.values.push(value);
            return id;
        };
        let key = fingerprint(&value);
        if let Some(id) = shared
            .by_key
            .get(&key)
            .and_then(|ids| ids.iter().copied().find(|&id| self.values[id] == value))
        {
            shared.refs[id] += 1;
            return id;
        }
        let id = if let Some(id) = shared.free.pop() {
            self.values[id] = value;
            shared.refs[id] = 1;
            id
        } else {
            let id = self.values.len();
            self.values.push(value);
            shared.refs.push(1);
            id
        };
        shared.index(key, id);
        id
    }

    pub(super) fn replace(&mut self, old: usize, value: Style) -> usize {
        let Some(shared) = &mut self.shared else {
            self.values[old] = value;
            return old;
        };
        // Release first so an unshared slot can be reused even when the new
        // value is unique. Repeated gutter/viewport changes cannot grow a
        // trail of abandoned styles.
        shared.refs[old] -= 1;
        if shared.refs[old] == 0 {
            shared.unindex(fingerprint(&self.values[old]), old);
            self.values[old] = Style::default();
            shared.free.push(old);
        }
        self.insert(value)
    }

    /// Returns old-to-new style indices once; later calls do nothing.
    pub(super) fn compact(&mut self) -> Option<Vec<usize>> {
        if self.shared.is_some() {
            return None;
        }
        let old = std::mem::take(&mut self.values);
        self.shared = Some(Shared::default());
        let remap = old.into_iter().map(|value| self.insert(value)).collect();
        self.values.shrink_to_fit();
        let shared = self.shared.as_mut().unwrap();
        shared.refs.shrink_to_fit();
        shared.by_key.shrink_to_fit();
        Some(remap)
    }
}

impl Shared {
    fn index(&mut self, key: u64, id: usize) {
        let ids = self.by_key.entry(key).or_default();
        if ids.len() < MAX_BUCKET {
            ids.push(id);
        }
    }

    fn unindex(&mut self, key: u64, id: usize) {
        if let Some(ids) = self.by_key.get_mut(&key) {
            ids.retain(|candidate| *candidate != id);
            if ids.is_empty() {
                self.by_key.remove(&key);
            }
        }
    }
}

fn fingerprint(style: &Style) -> u64 {
    let mut hash = 0xcbf29ce484222325_u64;
    let mut add = |value: u64| hash = (hash ^ value).wrapping_mul(0x100000001b3);
    add(style.display as u64);
    add(style.direction as u64);
    add(style.item_is_replaced as u64);
    for length in [
        style.size.width.into_raw(),
        style.size.height.into_raw(),
        style.min_size.width.into_raw(),
        style.min_size.height.into_raw(),
        style.max_size.width.into_raw(),
        style.max_size.height.into_raw(),
        style.margin.left.into_raw(),
        style.margin.right.into_raw(),
        style.margin.top.into_raw(),
        style.margin.bottom.into_raw(),
        style.padding.left.into_raw(),
        style.padding.right.into_raw(),
        style.padding.top.into_raw(),
        style.padding.bottom.into_raw(),
        style.flex_basis.into_raw(),
    ] {
        add(length_key(length));
    }
    hash
}

fn length_key(length: CompactLength) -> u64 {
    if length.is_calc() {
        length.calc_value().addr() as u64
    } else {
        (u64::from(length.value().to_bits()) << 8) | length.tag() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharing_and_replacement_keep_other_holders_and_recycle_dead_slots() {
        let mut styles = Styles::default();
        styles.insert(Style::default());
        styles.insert(Style::default());
        let ids = styles.compact().unwrap();
        assert_eq!(ids[0], ids[1]);
        let changed = Style {
            flex_grow: 2.0,
            ..Default::default()
        };
        let first = styles.replace(ids[0], changed.clone());
        assert_eq!(styles.get(ids[1]).flex_grow, 0.0);
        assert_eq!(styles.get(first), &changed);
        let second = styles.replace(ids[1], changed.clone());
        assert_eq!(first, second);
        for width in 0..100 {
            let value = Style {
                scrollbar_width: width as f32,
                ..changed.clone()
            };
            let id = styles.replace(first, value);
            let id = styles.replace(id, changed.clone());
            assert_eq!(id, second);
        }
        assert!(styles.values.len() <= 2);
    }

    #[test]
    fn fingerprint_collisions_never_merge_different_styles() {
        let mut styles = Styles::default();
        for width in 0..100 {
            styles.insert(Style {
                scrollbar_width: width as f32,
                ..Default::default()
            });
        }
        let ids = styles.compact().unwrap();
        for (width, id) in ids.into_iter().enumerate() {
            assert_eq!(styles.get(id).scrollbar_width, width as f32);
        }
        assert!(
            styles
                .shared
                .as_ref()
                .unwrap()
                .by_key
                .values()
                .all(|ids| ids.len() <= MAX_BUCKET)
        );
    }

    #[test]
    fn calc_handles_keep_their_identity_when_styles_are_shared() {
        let mut styles = Styles::default();
        for handle in [8, 16, 8] {
            let mut value = Style::default();
            value.size.width = taffy::Dimension::calc(std::ptr::without_provenance(handle));
            styles.insert(value);
        }
        let ids = styles.compact().unwrap();
        assert_eq!(ids[0], ids[2]);
        assert_ne!(ids[0], ids[1]);
    }

    #[cfg(feature = "grid")]
    #[test]
    fn grid_tracks_are_compared_even_when_the_fingerprint_matches() {
        use taffy::prelude::*;
        let mut styles = Styles::default();
        for width in [20.0, 40.0, 20.0] {
            styles.insert(Style {
                grid_template_columns: vec![length(width)],
                ..Default::default()
            });
        }
        let ids = styles.compact().unwrap();
        assert_eq!(ids[0], ids[2]);
        assert_ne!(ids[0], ids[1]);
    }
}
