//! Reuse a final paragraph's line measurements within one layout pass.

use super::*;
use std::rc::Weak;

// In measurement, edges with no advance contribute no pending box.
pub(super) fn inert(tail: &[InlineItem], basis: f32) -> bool {
    tail.iter()
        .all(|item| matches!(item, InlineItem::Edge { width, .. } if width.at(basis) == 0.0))
}

// PassText creates a distinct shape for each immutable style, string and
// direction. A weak reference prevents address reuse on cache eviction
// without keeping glyphs alive. Store absolute y to preserve rounding when
// fractional line heights accumulate after a heading.
pub(super) struct Probe {
    shape: Weak<Shaped>,
    width: Option<u32>,
    start: u32,
}

impl Probe {
    pub(super) fn new(shape: &Rc<Shaped>, width: Option<f32>, y: f32) -> Self {
        Self {
            shape: Rc::downgrade(shape),
            width: width.map(f32::to_bits),
            start: y.to_bits(),
        }
    }

    fn index(&self) -> usize {
        let address = (self.shape.as_ptr() as usize >> 4) as u32;
        let hash = address ^ self.width.unwrap_or(u32::MAX).rotate_left(11) ^ self.start;
        (hash.wrapping_mul(0x9e37_79b9) >> (32 - SLOTS.ilog2())) as usize
    }
}

const SLOTS: usize = 128;

// Direct mapped. A collision replaces a result, never aliases two probes.
#[doc(hidden)]
#[derive(Default)]
pub struct ParagraphMeasures {
    slots: Vec<Option<(Probe, Size, Option<f32>)>>,
}

impl ParagraphMeasures {
    pub(super) fn get(&self, key: &Probe) -> Option<(Size, Option<f32>)> {
        let (old, size, baseline) = self.slots.get(key.index())?.as_ref()?;
        (old.shape.ptr_eq(&key.shape) && old.width == key.width && old.start == key.start)
            .then_some((*size, *baseline))
    }

    pub(super) fn insert(&mut self, key: Probe, size: Size, baseline: Option<f32>) {
        if self.slots.is_empty() {
            self.slots.resize_with(SLOTS, || None);
        }
        let index = key.index();
        self.slots[index] = Some((key, size, baseline));
    }
}
