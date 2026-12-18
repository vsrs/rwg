//! Derived indexes on a retained list (ADR-0345, ADR-0346).
use super::*;
use std::cell::OnceCell;

// Keep the common case of an unindexed list to a single pointer. Indexes
// have independent lifetimes and are built only by their respective users.
#[derive(Default)]
pub(super) struct Cache(OnceCell<Box<Indexes>>);

#[derive(Default)]
struct Indexes {
    replay: OnceCell<replay::Index>,
    owners: OnceCell<Box<[(u32, u32)]>>,
}

// Derived data is neither part of the list's value nor shared across clones.
impl Clone for Cache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Cache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

impl Cache {
    pub(super) fn replay(&self) -> Option<&replay::Index> {
        self.0.get()?.replay.get()
    }

    pub(super) fn init_replay(&self, build: impl FnOnce() -> replay::Index) -> &replay::Index {
        self.0.get_or_init(Box::default).replay.get_or_init(build)
    }

    pub(super) fn replay_mut(&mut self) -> Option<&mut OnceCell<replay::Index>> {
        Some(&mut self.0.get_mut()?.replay)
    }

    pub(super) fn spans_changed(&mut self, old: &[NodeSpan], new: &[NodeSpan]) {
        if let Some(cache) = self.0.get_mut()
            && cache.owners.get().is_some()
            && (old.len() != new.len() || old.iter().zip(new).any(|(a, b)| a.owner != b.owner))
        {
            cache.owners.take();
        }
    }

    pub(super) fn forget_owners(&mut self) {
        if let Some(cache) = self.0.get_mut() {
            cache.owners.take();
        }
    }
}

const GROUP: usize = 256;

impl DisplayList {
    /// First span for this owner in paint completion order, including empty
    /// spans. The low bits are a locality hint (DOM slot for node keys).
    /// Owners may be out of order or repeated. Always verify the full key.
    pub fn span_for_owner(&self, owner: u64) -> Option<&NodeSpan> {
        let find = |s: &&NodeSpan| s.owner == owner;
        let spans = self.spans();
        if spans.len() < 1024 {
            return spans.iter().find(find);
        }
        // Avoid building an index for pointer activity near the top.
        let (first, rest) = spans.split_at(GROUP);
        if let Some(hit) = first.iter().find(find) {
            return Some(hit);
        }
        let chunks = rest.as_chunks::<GROUP>().0;
        let groups = self
            .cache
            .0
            .get_or_init(Box::default)
            .owners
            .get_or_init(|| {
                chunks
                    .iter()
                    .map(|chunk| {
                        chunk.iter().fold((u32::MAX, 0), |(lo, hi), span| {
                            let slot = span.owner as u32;
                            (lo.min(slot), hi.max(slot))
                        })
                    })
                    .collect()
            });
        let slot = owner as u32;
        for (&(lo, hi), chunk) in groups.iter().zip(chunks) {
            if (lo..=hi).contains(&slot)
                && let Some(hit) = chunk.iter().find(find)
            {
                return Some(hit);
            }
        }
        // A recorder can append more spans after its list was inspected.
        rest[groups.len() * GROUP..].iter().find(find)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_geom::Size;

    fn row(c: &mut RecordingCanvas, owner: u64) {
        c.enter_node(owner);
        c.fill_rect(Rect::new(1., 1., 2., 2.), Color::WHITE);
        c.leave_node();
    }

    fn long_list() -> RecordingCanvas {
        let mut c = RecordingCanvas::new(Size::new(100., 100.));
        for owner in 0..5 * GROUP {
            row(&mut c, owner as u64);
        }
        c
    }

    fn check(list: &DisplayList, keys: &[u64]) {
        for &owner in keys {
            assert_eq!(
                list.span_for_owner(owner),
                list.spans().iter().find(|s| s.owner == owner)
            );
        }
    }

    #[test]
    fn exact_first_owner_even_across_generations_and_unindexed_tail() {
        let mut c = long_list();
        assert_eq!(c.list().span_for_owner(3).unwrap().start, 3);
        assert!(c.list().cache.0.get().is_none());
        let index = 3 * GROUP;
        check(c.list(), &[index as u64, u64::MAX]);
        assert!(c.list().cache.0.get().is_some());
        // Append enough to cross a group boundary after indexing.
        for _ in 0..=GROUP {
            row(&mut c, index as u64);
        }
        let other = (7 << 32) | index as u64;
        c.enter_node(other);
        c.leave_node();
        check(c.list(), &[index as u64, other, other + 1, u64::MAX]);
        assert_eq!(
            c.list().span_for_owner(index as u64).unwrap().start as usize,
            index
        );
        c.reset(Size::new(100., 100.));
        assert!(c.list().span_for_owner(other).is_none());
    }

    #[test]
    fn out_of_order_groups_and_empty_splices_match_linear_search() {
        let mut c = canvas_with_empty_row();
        let keys = [0, 3, 21, 100, 200, 300, 555, 777, 8888, u64::MAX];
        check(&c, &keys);
        let mut sub = RecordingCanvas::new(Size::new(100., 100.));
        row(&mut sub, 8888);
        let sub = sub.finish();
        let empty = *c.span_for_owner(8888).unwrap();
        assert_eq!(empty.start, empty.end);
        c.splice_subtree(
            empty.start as usize..empty.end as usize,
            sub.cmds(),
            sub.spans(),
        );
        assert!(c.cache.0.get().unwrap().owners.get().is_none());
        check(&c, &keys);
        assert_eq!(c.span_for_owner(8888).unwrap().end, empty.start + 1);
    }

    fn canvas_with_empty_row() -> DisplayList {
        let mut c = RecordingCanvas::new(Size::new(100., 100.));
        for i in 0..5 * GROUP {
            if i == 2 * GROUP {
                c.enter_node(8888);
                c.leave_node();
            }
            row(&mut c, (i as u64 * 71) % 1031);
        }
        c.finish()
    }

    #[test]
    fn span_groups_survive_offset_changes_and_refresh_after_owner_edits() {
        let mut list = long_list().finish();
        let at = 2 * GROUP;
        let key = at as u64;
        let keys = [0, key - 1, key, key + 1, 1200, 9000, 9999];
        check(&list, &keys);
        let mut c = RecordingCanvas::new(Size::new(100., 100.));
        c.enter_node(key);
        for _ in 0..2 {
            c.fill_rect(Rect::new(1., 1., 2., 2.), Color::WHITE);
        }
        c.leave_node();
        let replacement = c.finish();
        list.splice_subtree(at..at + 1, replacement.cmds(), replacement.spans());
        assert!(list.cache.0.get().unwrap().owners.get().is_some());
        check(&list, &keys);
        assert_eq!(list.span_for_owner(1200).unwrap().start, 1201);

        // Add a new descendant, then change its owner without changing
        // either length. Its ID is outside the previous group's range.
        for child in [9000, 9999] {
            let mut c = RecordingCanvas::new(Size::new(100., 100.));
            c.enter_node(key);
            row(&mut c, child);
            c.leave_node();
            let span = *list.span_for_owner(key).unwrap();
            let sub = c.finish();
            list.splice_subtree(
                span.start as usize..span.end as usize,
                sub.cmds(),
                sub.spans(),
            );
            assert!(list.cache.0.get().unwrap().owners.get().is_none());
            check(&list, &keys);
            assert_eq!(list.span_for_owner(child).unwrap().start as usize, at);
        }
        let copy = list.clone();
        assert_eq!(list, copy);
        assert!(copy.cache.0.get().is_none());
    }
}
