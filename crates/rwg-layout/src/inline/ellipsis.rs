//! Single-line text-overflow. Work on the final paint fragments only.
//! Intrinsic sizes, source text and editable line maps keep the full line.

use super::*;

const MARK: &str = "\u{2026}";

impl InlineLayout {
    pub(crate) fn ellipsize(
        &mut self,
        node: NodeId,
        style: &ComputedStyle,
        width: f32,
        shaper: &mut dyn TextShaper,
    ) {
        let Some(first) = self.fragments.first() else {
            return;
        };
        if self.size.w <= width + WRAP_EPSILON
            || !self.atoms.is_empty()
            || self.fragments.iter().any(|f| f.row != 0)
        {
            return;
        }

        let rtl = style.direction.is_rtl();
        let marker = shaper.shape(MARK, style);
        let room = width - marker.width;
        if room < 0.0 {
            self.fragments.clear();
            return;
        }
        let marker_style = if first.node == Some(node) {
            first.style.clone()
        } else {
            Rc::new(style.clone())
        };
        let mut used = 0.0f32;
        // The layout already resolved visual order. Keep the start side
        // of the line, including gaps between differently styled pieces.
        let full = self.size.w;
        self.fragments.retain_mut(|f| {
            let start = if rtl { full - f.rect.right() } else { f.rect.x };
            if start >= room {
                return false;
            }
            if start + f.rect.w > room {
                f.fit_end(room - start, rtl, shaper);
                if f.text.is_empty() {
                    return false;
                }
            }
            if rtl {
                f.rect.x = width - start - f.rect.w;
            }
            used = used.max(start + f.rect.w);
            true
        });

        // A separate run keeps the marker in the block's font and color.
        // Its empty source span introduces no selectable characters.
        let x = if rtl { room - used } else { used };
        let baseline = self.first_baseline.unwrap_or(marker.ascent);
        self.fragments.push(TextFragment {
            text: MARK.into(),
            style: marker_style,
            node: Some(node),
            rect: Rect::new(
                x,
                baseline - marker.ascent,
                marker.width,
                marker.line_height(),
            ),
            runs: marker.runs,
            ascent: marker.ascent,
            item: 0,
            src: 0..0,
            row: 0,
            rtl,
        });
    }
}

impl TextFragment {
    /// Only the fragment crossing the cut needs cluster advances. Its
    /// displayed text already accounts for collapsed whitespace.
    fn fit_end(&mut self, room: f32, rtl: bool, shaper: &mut dyn TextShaper) {
        let shape = shaper.shape_dir(&self.text, &self.style, self.rtl);
        let len = self.text.len();
        let (start, end) = if self.rtl == rtl {
            (0, fit_cut(&shape, 0, len, room, 0.0))
        } else {
            // The piece reads against the paragraph. Keep its logical tail.
            let mut used = 0.0;
            let mut start = len;
            for c in shape.clusters.iter().rev() {
                if used + c.advance > room {
                    break;
                }
                used += c.advance;
                start = c.start as usize;
            }
            (start, len)
        };
        self.rect.w = shape.range_width(start, end);
        self.runs = shape.slice_runs(start, end);
        self.text.truncate(end);
        self.text.drain(..start);
        self.src.start += start as u32;
        self.src.end -= (len - end) as u32;
    }
}
