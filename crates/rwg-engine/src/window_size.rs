//! The window size a page asks for (ADR-0187): `<html>`'s `width` /
//! `height` as `fit-content`, `max-content`, `min-content` or a length,
//! within the host's limits (a monitor's work area) and `<html>`'s own
//! `min-` / `max-` sizes. A host asks before it creates the window.

use crate::layout_phase::MeasureAdapter;
use crate::{Document, TextMeasure};
use rwg_css::values::LengthValue;
use rwg_geom::Size;

/// What the page asks of each axis: `None` where it doesn't.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ContentSize {
    pub width: Option<f32>,
    pub height: Option<f32>,
}

impl Document {
    /// The window client size (DIP) the page asks for, `limits` its most:
    /// `<html>`'s `width` / `height` - `fit-content` (the page's content
    /// size, at most the limit), `max-content`, `min-content`, or a length -
    /// then its `min-` / `max-width` / `-height`. A content height is
    /// the page's at the width it gets, `<body>`'s margins included. An
    /// axis `<html>` leaves `auto` is `None`: the host's own size holds.
    ///
    /// Lays the page out at `limits` (then at the width chosen), so a host
    /// calls it once the page is loaded and before it shows the window;
    /// its own viewport comes after.
    pub fn content_size(&mut self, measure: &mut dyn TextMeasure, limits: Size) -> ContentSize {
        let previous = std::mem::replace(&mut self.inner.borrow_mut().lifecycle.measuring, true);
        let size = self.measure_content_size(measure, limits);
        let pending = {
            let mut d = self.inner.borrow_mut();
            d.lifecycle.measuring = previous;
            d.lifecycle.ready_pending
        };
        if pending {
            self.dirty_flag.set(true);
        }
        size
    }

    fn measure_content_size(&mut self, measure: &mut dyn TextMeasure, limits: Size) -> ContentSize {
        self.set_viewport(limits);
        self.pump(measure);
        // `<html>`'s sizes: what the page asks of the window
        let sizes = {
            let d = self.inner.borrow();
            d.html_element().and_then(|h| d.styles.get(&h)).map(|hs| {
                (
                    hs.width,
                    hs.height,
                    hs.min_width,
                    hs.max_width,
                    hs.min_height,
                    hs.max_height,
                )
            })
        };
        let Some((want_w, want_h, min_w, max_w, min_h, max_h)) = sizes else {
            return ContentSize::default();
        };
        let px = |l: LengthValue| match l {
            LengthValue::Dip(v) => Some(v),
            _ => None,
        };
        let clamp = |v: f32, min: LengthValue, max: LengthValue, limit: f32| {
            let v = px(max).map_or(v, |m| v.min(m));
            let v = px(min).map_or(v, |m| v.max(m));
            v.min(limit).max(1.0)
        };

        let width = match want_w {
            l if l.is_intrinsic() => {
                let (min, max) = self.page_widths(measure, limits);
                let w = match l {
                    LengthValue::MinContent => min,
                    LengthValue::MaxContent => max,
                    _ => max.min(limits.w).max(min),
                };
                Some(clamp(w, min_w, max_w, limits.w))
            }
            l => px(l).map(|w| clamp(w, min_w, max_w, limits.w)),
        };
        let height = match want_h {
            l if l.is_intrinsic() => {
                // the page's height at the width it gets
                self.set_viewport(Size::new(width.unwrap_or(limits.w), limits.h));
                self.pump(measure);
                let h = self.inner.borrow().layout.root_size.h;
                Some(clamp(h, min_h, max_h, limits.h))
            }
            l => px(l).map(|h| clamp(h, min_h, max_h, limits.h)),
        };
        ContentSize { width, height }
    }

    /// The page's min- and max-content widths: `<body>`'s, with its
    /// margins.
    fn page_widths(&mut self, measure: &mut dyn TextMeasure, limits: Size) -> (f32, f32) {
        let d = self.inner.borrow();
        let body = d.body();
        let fallback = rwg_css::ComputedStyle::initial();
        let styles = &d.styles;
        let style_of = |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback);
        let natural = |url: &str| {
            d.natural_image(url)
                .map(|h| Size::new(h.0.width as f32, h.0.height as f32))
        };
        let Some((min, max, _)) = rwg_layout::content_widths_of(
            &d.dom,
            body,
            limits,
            style_of,
            MeasureAdapter(measure, &d.label_widths),
            Some(&natural),
        ) else {
            return (limits.w, limits.w);
        };
        let bs = style_of(body);
        let m = |l: LengthValue| match l {
            LengthValue::Dip(v) => v,
            _ => 0.0,
        };
        let margins = m(bs.margin.left) + m(bs.margin.right);
        (min + margins, max + margins)
    }
}
