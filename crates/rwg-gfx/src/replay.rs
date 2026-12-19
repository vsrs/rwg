//! Sparse bounds for repeated partial redraws (ADR-0345).
use super::*;
use std::any::TypeId;
use std::cell::Cell;
use std::ops::Range;

// Enough for a typical row of cells without visiting too much unrelated
// content on a hit. See the 32/64/128 comparison in ADR-0345.
const BLOCK: usize = 64;
const MIN_COMMANDS: usize = 1024;

pub(super) struct Index {
    key: TypeId,
    blocks: Box<[Block]>,
}

struct Block {
    end: u32,
    summary: Cell<Option<Summary>>,
}

#[derive(Clone, Copy)]
struct Summary {
    bounds: Rect,
    bounded: bool,
    materials: bool,
    opacity: bool,
}

impl Cache {
    pub(super) fn splice(&mut self, range: Range<usize>, delta: i64) {
        let Some(slot) = self.replay_mut() else {
            return;
        };
        let Some(index) = slot.get_mut() else {
            return;
        };
        let first = index
            .blocks
            .partition_point(|b| b.end as usize <= range.start);
        if delta == 0 {
            for b in &index.blocks[first..] {
                b.summary.set(None);
                if b.end as usize >= range.end {
                    break;
                }
            }
            return;
        }
        // Absorb a small insertion/deletion in one block. The following
        // blocks keep the same commands, only their end offsets move.
        let start = if first == 0 {
            0
        } else {
            index.blocks[first - 1].end
        };
        let Some(b) = index.blocks.get(first) else {
            return;
        };
        let len = i64::from(b.end - start) + delta;
        if range.end > b.end as usize
            || !(1..=2 * BLOCK as i64).contains(&len)
            || i64::from(index.blocks.last().unwrap().end) + delta > i64::from(u32::MAX)
        {
            slot.take();
            return;
        }
        b.summary.set(None);
        for b in &mut index.blocks[first..] {
            b.end = (i64::from(b.end) + delta) as u32;
        }
    }

    fn blocks(&self, cmds: &[DrawCmd], c: &dyn Canvas) -> &[Block] {
        if cmds.len() < MIN_COMMANDS || cmds.len() > u32::MAX as usize {
            return &[];
        }
        let Some(key) = c.replay_cache_key() else {
            return &[];
        };
        let index = self.init_replay(|| {
            let budget = cmds.len().div_ceil(BLOCK);
            let mut blocks = Vec::with_capacity(budget);
            let mut start = 0;
            // Bound storage even with thousands of unmatched pushes. Any
            // unindexed tail takes the same path as a small list.
            while start < cmds.len() && blocks.len() < 2 * budget {
                let window = &cmds[start..cmds.len().min(start.saturating_add(BLOCK))];
                start += balanced_prefix(window);
                blocks.push(Block {
                    end: start as u32,
                    summary: Cell::new(None),
                });
            }
            Index {
                key,
                blocks: blocks.into_boxed_slice(),
            }
        });
        if index.key == key { &index.blocks } else { &[] }
    }
}

// End on a scope boundary. Leave long enclosing transforms (page scroll)
// on the ordinary path so inner blocks stay in their local coordinates.
fn balanced_prefix(cmds: &[DrawCmd]) -> usize {
    let mut end = 0;
    let mut depth = 0;
    for (i, cmd) in cmds.iter().enumerate() {
        if cmd.is_push() {
            depth += 1;
        } else if cmd.is_pop() {
            if depth == 0 {
                break;
            }
            depth -= 1;
        }
        if depth == 0 {
            end = i + 1;
        }
    }
    end.max(1)
}

fn opacity(cmd: &DrawCmd) -> bool {
    matches!(cmd, DrawCmd::PushOpacity(_))
}

fn material(cmd: &DrawCmd) -> bool {
    matches!(
        cmd,
        DrawCmd::Material { .. } | DrawCmd::BackgroundMaterial { .. }
    )
}

fn bounds(cmd: &DrawCmd, c: &dyn Canvas) -> Option<Rect> {
    // Damage estimates can miss font overhangs or backend blur kernels.
    match cmd {
        DrawCmd::Glyphs { origin, runs, .. } => c.glyph_bounds(*origin, runs),
        DrawCmd::BoxShadow { .. } | DrawCmd::BackgroundShadow { .. } => None,
        _ => cmd.ink(),
    }
}

// A clip bounds everything in it, even shadows or unknown glyphs. Recheck
// balance here: set_cmd and equal-length splices can change scope boundaries.
fn block_bounds(cmds: &[DrawCmd], c: &dyn Canvas) -> Option<Rect> {
    let (mut left, mut top) = (f32::INFINITY, f32::INFINITY);
    let (mut right, mut bottom) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut depth = 0usize;
    for cmd in cmds {
        let rect = match cmd {
            DrawCmd::PushClip { rect, .. } => {
                depth += 1;
                if depth > 1 {
                    continue;
                }
                *rect
            }
            DrawCmd::PopClip => {
                depth = depth.checked_sub(1)?;
                continue;
            }
            _ if cmd.is_push() || cmd.is_pop() => return None,
            _ if depth > 0 => continue,
            _ => bounds(cmd, c)?,
        };
        if rect.is_empty()
            || ![rect.x, rect.y, rect.right(), rect.bottom()]
                .iter()
                .all(|v| v.is_finite())
        {
            return None;
        }
        left = left.min(rect.x);
        top = top.min(rect.y);
        right = right.max(rect.right());
        bottom = bottom.max(rect.bottom());
    }
    let ink = Rect::from_ltrb(left, top, right, bottom);
    // Large coordinates can round a reconstructed edge inward.
    (depth == 0
        && ink.w.is_finite()
        && ink.h.is_finite()
        && ink.right() >= right
        && ink.bottom() >= bottom)
        .then_some(ink)
}

impl Block {
    fn summary(&self, cmds: &[DrawCmd], c: &dyn Canvas) -> Summary {
        if let Some(summary) = self.summary.get() {
            return summary;
        }
        let ink = block_bounds(cmds, c);
        let summary = Summary {
            bounds: ink.unwrap_or(Rect::ZERO),
            bounded: ink.is_some(),
            materials: cmds.iter().any(material),
            // A bounded block can contain clips, but never opacity scopes.
            opacity: ink.is_none() && cmds.iter().any(opacity),
        };
        self.summary.set(Some(summary));
        summary
    }
}

impl DisplayList {
    /// Whether any draw uses a material, including outside the current clip.
    /// The Windows backend selects text antialiasing for the entire frame.
    pub fn has_materials(&self) -> bool {
        self.any_command(material, |s| s.materials)
    }

    /// Whether a backend needs to compute transparency layer bounds.
    /// Includes offscreen groups, since pushes are replayed in list order.
    pub fn has_opacity_groups(&self) -> bool {
        self.any_command(opacity, |s| s.opacity)
    }

    fn any_command(
        &self,
        matches: impl Fn(&DrawCmd) -> bool,
        cached: impl Fn(Summary) -> bool,
    ) -> bool {
        let mut start = 0;
        if let Some(index) = self.cache.replay() {
            for b in &index.blocks {
                let end = b.end as usize;
                if b.summary
                    .get()
                    .map_or_else(|| self.cmds[start..end].iter().any(&matches), &cached)
                {
                    return true;
                }
                start = end;
            }
        }
        // A recorder may append commands after its list was inspected.
        self.cmds[start..].iter().any(matches)
    }

    /// Replay into an already clipped canvas. `damage` is an outer bound
    /// in display-list coordinates, including the backend's antialias fringe.
    /// This skips work outside that bound without installing a clip itself.
    pub fn replay_clipped(&self, c: &mut dyn Canvas, damage: Rect) {
        let mut matrix = Affine::IDENTITY;
        let mut visible = true;
        let mut stack = [(matrix, visible); DAMAGE_DEPTH];
        let mut depth = 0;
        let blocks = self.cache.blocks(&self.cmds, c);
        let mut start = 0;
        for block in blocks.iter().map(Some).chain(std::iter::once(None)) {
            let end = block.map_or(self.len(), |b| b.end as usize);
            let cmds = &self.cmds[start..end];
            let base = start;
            start = end;
            if let Some(b) = block {
                let summary = b.summary(cmds, c);
                if summary.bounded && (!visible || !touches_damage(matrix, summary.bounds, damage))
                {
                    continue;
                }
            }
            for (i, cmd) in cmds.iter().enumerate() {
                if cmd.is_push() {
                    let Some(slot) = stack.get_mut(depth) else {
                        // The backend already holds the open scopes. Finish in
                        // order, including their pops, without further culling.
                        for rest in &self.cmds[base + i..] {
                            Self::replay_one(rest, c);
                        }
                        return;
                    };
                    *slot = (matrix, visible);
                    depth += 1;
                }
                match cmd {
                    DrawCmd::PushTransform(t) => matrix = t.then(matrix),
                    DrawCmd::PushClip { rect, .. } => {
                        visible &= touches_damage(matrix, *rect, damage);
                    }
                    DrawCmd::PushOpacity(_) => {}
                    DrawCmd::PopTransform | DrawCmd::PopClip | DrawCmd::PopOpacity => {
                        depth = depth.saturating_sub(1);
                        (matrix, visible) = stack[depth];
                    }
                    _ if !visible => continue,
                    _ => {
                        if let Some(rect) = bounds(cmd, c)
                            && !touches_damage(matrix, rect, damage)
                        {
                            continue;
                        }
                    }
                }
                Self::replay_one(cmd, c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_geom::Size;

    fn canvas() -> RecordingCanvas {
        RecordingCanvas::new(Size::new(100., 100.))
    }

    fn clipped(list: &DisplayList) -> DisplayList {
        let mut out = canvas();
        list.replay_clipped(&mut out, Rect::new(1., 1., 2., 2.));
        out.finish()
    }

    fn offscreen() -> RecordingCanvas {
        let mut c = canvas();
        for _ in 0..MIN_COMMANDS {
            c.fill_rect(Rect::new(200., 0., 10., 10.), Color::WHITE);
        }
        c
    }

    fn visible() -> DrawCmd {
        DrawCmd::FillRect {
            rect: Rect::new(0., 0., 5., 5.),
            color: Color::BLACK,
        }
    }

    #[test]
    fn replay_cache_is_lazy_and_bounded() {
        let small = canvas().finish();
        clipped(&small);
        assert!(small.cache.replay().is_none());
        let large = offscreen().finish();
        large.replay(&mut canvas());
        assert!(large.cache.replay().is_none());
        clipped(&large);
        let index = large.cache.replay().unwrap();
        assert_eq!(index.blocks.len(), MIN_COMMANDS.div_ceil(BLOCK));
        assert!(size_of::<Block>() <= 24);
        eprintln!(
            "list {}, cache {}, index {}, block {} bytes",
            size_of::<DisplayList>(),
            size_of::<Cache>(),
            size_of::<Index>(),
            size_of::<Block>()
        );
    }

    #[test]
    fn indexed_replay_preserves_scopes_across_blocks_and_overflow() {
        let mut c = offscreen();
        for _ in 0..=DAMAGE_DEPTH {
            c.push_transform(Affine::IDENTITY);
        }
        c.fill_rect(Rect::new(500., 500., 5., 5.), Color::WHITE);
        for _ in 0..=DAMAGE_DEPTH {
            c.pop_transform();
        }
        let list = c.finish();
        assert_eq!(clipped(&list).cmds(), &list.cmds()[MIN_COMMANDS..]);
    }

    #[test]
    fn indexed_clips_skip_entire_scopes_and_follow_page_scroll() {
        let mut c = canvas();
        c.push_transform(Affine::IDENTITY);
        for i in 0..500 {
            let rect = Rect::new(0., i as f32 * 10., 10., 10.);
            c.push_clip_rect(rect, Corners::ZERO);
            c.fill_rect(rect, Color::WHITE);
            c.pop_clip();
        }
        c.pop_transform();
        let mut list = c.finish();
        let first = clipped(&list);
        assert!(first.len() < BLOCK + 4);
        assert!(matches!(first.cmds()[2], DrawCmd::FillRect { rect, .. } if rect.y == 0.));
        list.set_cmd(0, DrawCmd::PushTransform(Affine::translate(0., -4000.)));
        let blocks = &list.cache.replay().unwrap().blocks;
        assert_eq!(
            blocks.iter().filter(|b| b.summary.get().is_none()).count(),
            1
        );
        assert!(
            clipped(&list)
                .iter()
                .any(|cmd| matches!(cmd, DrawCmd::FillRect { rect, .. } if rect.y == 4000.))
        );
        assert_eq!(list, list.clone());
        assert!(list.clone().cache.replay().is_none());
    }

    #[test]
    fn indexed_splices_recheck_changed_blocks_and_preserve_the_suffix() {
        let mut list = offscreen().finish();
        assert!(clipped(&list).is_empty());
        let far = list.cmds()[0].clone();
        list.splice_subtree(BLOCK - 1..BLOCK + 1, &[visible(), visible()], &[]);
        assert_eq!(clipped(&list).len(), 2);
        list.splice_subtree(5..5, &[visible()], &[]);
        assert!(list.cache.replay().is_some());
        assert_eq!(clipped(&list).len(), 3);
        list.splice_subtree(5..6, &[], &[]);
        list.set_cmd(BLOCK, far);
        assert_eq!(clipped(&list).cmds(), &[visible()]);
        list.splice_subtree(BLOCK - 1..BLOCK + 1, &[visible()], &[]);
        assert!(list.cache.replay().is_none());
        assert_eq!(clipped(&list).cmds(), &[visible()]);
    }

    #[test]
    fn opacity_query_tracks_edits_and_unindexed_tail() {
        let mut c = offscreen();
        assert!(!c.list().has_opacity_groups());
        clipped(c.list());
        c.push_opacity(0.5);
        c.pop_opacity();
        assert!(c.list().has_opacity_groups());
        let mut list = offscreen().finish();
        clipped(&list);
        let old = list.cmds()[BLOCK..BLOCK + 2].to_vec();
        let group = [DrawCmd::PushOpacity(0.5), DrawCmd::PopOpacity];
        for (replacement, expected) in [(&group[..], true), (&old[..], false)] {
            list.splice_subtree(BLOCK..BLOCK + 2, replacement, &[]);
            assert_eq!(list.has_opacity_groups(), expected);
            clipped(&list);
            assert_eq!(list.has_opacity_groups(), expected);
        }
    }

    #[test]
    fn material_outside_damage_still_controls_the_frame() {
        let mut list = offscreen().finish();
        assert!(clipped(&list).is_empty());
        assert!(!list.has_materials());
        let old = list.cmds()[BLOCK].clone();
        list.set_cmd(
            BLOCK,
            DrawCmd::BackgroundMaterial {
                rect: Rect::new(500., 500., 5., 5.),
                corners: Corners::ZERO,
                names: "mica".into(),
            },
        );
        assert!(list.has_materials());
        assert!(clipped(&list).is_empty());
        assert!(list.has_materials());
        list.set_cmd(BLOCK, old);
        assert!(!list.has_materials());
    }

    #[test]
    fn unknown_ink_and_appended_commands_are_never_lost() {
        let mut c = offscreen();
        assert!(clipped(c.list()).is_empty());
        c.draw_glyphs(Point::new(300., 200.), &[], Color::BLACK);
        c.material(Rect::new(10., 10., 5., 5.), Corners::ZERO, "mica");
        assert!(c.list().has_materials());
        assert_eq!(clipped(c.list()).len(), 1);
        let fresh = c.list().clone();
        assert_eq!(clipped(&fresh), clipped(c.list()));
        c.reset(Size::new(100., 100.));
        assert!(clipped(c.list()).is_empty());
        assert!(!c.list().has_materials());
    }
}
