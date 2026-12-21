//! Short plain-text cells can outlive a page rebuild (e.g. a frameset drag).
//! Keep just the last page's bounded working set, independently of its arena.
use crate::{
    ComputedStyle, DomId, NodeMap, Size, build,
    inline::{InlineItem, InlineLayout},
};
use rwg_css::properties::{TextAlign, WhiteSpace};
use std::rc::Rc;

type Probe = (i32, Size, Option<f32>);
type Key = (u32, u32, u32);

struct Entry {
    style: Rc<ComputedStyle>,
    text: String,
    probes: Vec<Probe>,
    lines: Option<(Key, Rc<InlineLayout>)>,
    seen: bool,
}

#[derive(Default)]
pub(crate) struct CellText {
    pub backend: u64,
    entries: NodeMap<Entry>,
}

impl CellText {
    pub fn new(backend: u64) -> Box<Self> {
        Box::new(Self {
            backend,
            ..Self::default()
        })
    }

    pub fn seed(&mut self, id: DomId, items: &[InlineItem], probes: &mut Vec<Probe>) {
        let [
            InlineItem::Text {
                text,
                style,
                node: Some(node),
            },
        ] = items
        else {
            return;
        };
        if *node != id || text.len() > 256 {
            return;
        }
        // Never keep a history of visited virtual rows or grow with a huge
        // static table. An evicted cell takes the ordinary measurement path.
        if self.entries.len() >= 1024 && !self.entries.contains_key(&id) {
            return;
        }
        let entry = self.entries.entry(id).or_insert_with(|| Entry {
            style: style.clone(),
            text: text.clone(),
            probes: Vec::new(),
            lines: None,
            seen: false,
        });
        if entry.text != *text || entry.style != *style {
            entry.style = style.clone();
            entry.text.clone_from(text);
            entry.lines = None;
            entry.probes.clear();
        }
        entry.seen = true;
        probes.clone_from(&entry.probes);
    }

    pub fn lines(
        &mut self,
        id: DomId,
        key: Key,
        probes: &[Probe],
        make: impl FnOnce() -> InlineLayout,
    ) -> Option<Rc<InlineLayout>> {
        let entry = self.entries.get_mut(&id).filter(|e| e.seen)?;
        // A left-aligned nowrap run is independent of positive width unless
        // the width chooses an ellipsis cut. Height affects vertical-align.
        let style = &entry.style;
        let key = if key.0 != 0
            && style.white_space == WhiteSpace::Nowrap
            && !style.ellipsizes()
            && (style.text_align == TextAlign::Left
                || (style.text_align == TextAlign::Start
                    && build::base_direction(style) == Some(false)))
        {
            (1, 0, key.2)
        } else {
            key
        };
        if let Some((old, lines)) = &entry.lines
            && *old == key
        {
            return Some(lines.clone());
        }
        let lines = Rc::new(make());
        entry.probes.clear();
        entry.probes.extend(
            probes
                .iter()
                .copied()
                .filter(|(k, ..)| matches!(*k, i32::MIN | i32::MAX)),
        );
        entry.lines = Some((key, lines.clone()));
        Some(lines)
    }

    pub fn finish(&mut self) {
        self.entries
            .retain(|_, entry| std::mem::take(&mut entry.seen));
    }
}
