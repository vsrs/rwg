//! List markers (ADR-0172): the bullet or number of a `display: list-item`
//! element, laid out once the boxes and lines are in place.
//!
//! A marker sits outside its item, by its first line (its own text, or the
//! first descendant's that has lines):
//! - a bullet (`disc`, `circle`, `square`) is a shape, not a glyph - no
//!   font needs the character, nothing is shaped - a third of an em across,
//!   centred in the list's indent (the item's left margin, else the list's
//!   left margin, else its left padding, at least 10px) and on the middle of
//!   the first line's x-height (0.3em above its baseline), level with its
//!   lower-case letters;
//! - a number is text, right-aligned half its ascent left of the item's
//!   border box, on the first line's baseline. It counts the item's
//!   list-item siblings, from `<ol start>` (`reversed` counts down),
//!   restarting at a `<li value>`; each distinct text and style is shaped
//!   once per pass.
//!
//! An `inside` marker (ADR-0175) is part of the item's first line instead:
//! a spacer of its width (a bullet and 0.4em, or the number and half its
//! ascent) leads the item's inline content, the text flows after it, and
//! the marker is drawn where the line put the spacer. An item whose
//! content starts with a block has no line of its own to lead; its marker
//! stays outside.

use rwg_css::ident;
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use rwg_css::properties::{ComputedStyle, ListStylePosition, ListStyleType};
use rwg_dom::{Dom, NodeId as DomId};
use rwg_geom::Rect;
use rwg_gfx::GlyphRun;

use crate::{LayoutTree, TextMeasure};

/// What a marker draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkerShape {
    /// a filled circle
    Disc,
    /// a circle's outline
    Circle,
    /// a filled square
    Square,
    /// [`Marker::text`]
    Text,
}

/// A laid-out list marker.
#[derive(Clone, Debug)]
pub struct Marker {
    pub shape: MarkerShape,
    /// a number's text; empty for a bullet
    pub text: String,
    /// a bullet's square, or a number's line box; document coordinates
    pub rect: Rect,
    /// `rect.y + ascent` is the baseline
    pub ascent: f32,
    /// pre-shaped glyphs; empty without a shaping backend (paint shapes
    /// `text`)
    pub runs: Rc<[GlyphRun]>,
}

/// The marker text for item number `n`.
pub fn marker_text(kind: ListStyleType, n: i64) -> Option<String> {
    use ListStyleType as T;
    Some(match kind {
        T::None => return None,
        T::Disc => "\u{2022}".into(),
        T::Circle => "\u{25E6}".into(),
        T::Square => "\u{25AA}".into(),
        // small triangles, as browsers draw them; a right-to-left line's
        // closed one points left (`lay_out`)
        T::DisclosureOpen => "\u{25BE}".into(),
        T::DisclosureClosed => "\u{25B8}".into(),
        T::Decimal => format!("{n}."),
        T::DecimalLeadingZero if (0..10).contains(&n) => format!("0{n}."),
        T::DecimalLeadingZero => format!("{n}."),
        T::LowerAlpha => format!("{}.", alpha(n).unwrap_or_else(|| n.to_string())),
        T::UpperAlpha => format!(
            "{}.",
            alpha(n).map_or_else(|| n.to_string(), |s| s.to_uppercase())
        ),
        T::LowerRoman => format!("{}.", roman(n).unwrap_or_else(|| n.to_string())),
        T::UpperRoman => format!(
            "{}.",
            roman(n).map_or_else(|| n.to_string(), |s| s.to_uppercase())
        ),
    })
}

/// `a`, `b`, ... `z`, `aa`, `ab`, ...; `None` below 1.
fn alpha(n: i64) -> Option<String> {
    if n < 1 {
        return None;
    }
    let mut n = n;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).ok()
}

/// Lower-case roman numerals for 1 ..= 3999; `None` outside.
fn roman(n: i64) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    const SYMBOLS: [(i64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, ident::I),
    ];
    let mut n = n;
    let mut out = String::new();
    for (v, s) in SYMBOLS {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    Some(out)
}

/// The [`AtomBox::key`](crate::inline::AtomBox::key) of an `inside`
/// marker's spacer among its line's atomic boxes; it has no node.
pub const INSIDE_MARKER: u64 = u64::MAX;

/// The shape of a bullet `kind`; `None` for a number (or `none`).
fn bullet(kind: ListStyleType) -> Option<MarkerShape> {
    match kind {
        ListStyleType::Disc => Some(MarkerShape::Disc),
        ListStyleType::Circle => Some(MarkerShape::Circle),
        ListStyleType::Square => Some(MarkerShape::Square),
        _ => None,
    }
}

/// A bullet's diameter: a third of an em.
fn bullet_size(cs: &ComputedStyle) -> f32 {
    (cs.font_size / 3.0).max(3.0)
}

/// Whether `n` is a list item with an `inside` marker that draws something.
pub(crate) fn has_inside_marker(cs: &ComputedStyle) -> bool {
    cs.list_item
        && cs.inh().list_style_position == ListStylePosition::Inside
        && cs.inh().list_style_type != ListStyleType::None
}

/// How wide the `inside` marker of list item `li` is in its line: a bullet
/// and a 0.4em gap, or the number's text and half its ascent.
pub(crate) fn inside_width<'s, S>(
    dom: &Dom,
    li: DomId,
    style_of: S,
    measure: &mut dyn TextMeasure,
    last: &Cell<Option<(DomId, i64)>>,
) -> Option<f32>
where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    let cs = style_of(li);
    let kind = cs.inh().list_style_type;
    if bullet(kind).is_some() {
        return Some(bullet_size(cs) + cs.font_size * 0.4);
    }
    let is_item = |n: DomId| dom.node(n).is_element() && style_of(n).list_item;
    let text = marker_text(kind, number_of(dom, li, is_item, last))?;
    let s = measure.shape(&text, cs);
    Some(s.width + s.ascent / 2.0)
}

/// The number of list item `li`, by [`lay_out`]'s rules, counted back to
/// the list's start, a `<li value>` or `last` - the item numbered before,
/// so a long list is counted once, not once per item.
fn number_of(
    dom: &Dom,
    li: DomId,
    is_item: impl Fn(DomId) -> bool,
    last: &Cell<Option<(DomId, i64)>>,
) -> i64 {
    let list = dom.parent(li);
    let reversed = list.is_some_and(|l| dom.get_attribute(l, ident::REVERSED).is_some());
    let step = if reversed { -1 } else { 1 };
    // the items after `c` up to `li`, `li` included
    let mut after = 0i64;
    let mut at = Some(li);
    let n = loop {
        let Some(c) = at else {
            let start = list
                .and_then(|l| attr_int(dom, l, ident::START))
                .unwrap_or_else(|| {
                    if reversed {
                        list.map_or(0, |l| {
                            dom.children(l).filter(|&c| is_item(c)).count() as i64
                        })
                    } else {
                        1
                    }
                });
            break start + step * (after - 1);
        };
        if is_item(c) {
            if let Some(v) = attr_int(dom, c, ident::VALUE) {
                break v + step * after;
            }
            if c != li
                && let Some((p, pn)) = last.get()
                && p == c
            {
                break pn + step * after;
            }
            after += 1;
        }
        at = dom.prev_element_sibling(c);
    };
    last.set(Some((li, n)));
    n
}

/// `n`'s first line, document coordinates - its own text's, else the first
/// laid-out descendant's with lines: `(top, height, baseline)`.
fn first_line(dom: &Dom, out: &LayoutTree, n: DomId, depth: u32) -> Option<(f32, f32, f32)> {
    if let (Some(il), Some(b)) = (out.inline.get(&n), out.boxes.get(&n))
        && let Some(f) = il.fragments.iter().find(|f| !f.text.trim().is_empty())
    {
        let top = b.content_box.y + f.rect.y;
        return Some((top, f.rect.h, top + f.ascent));
    }
    if depth >= 8 {
        return None;
    }
    dom.box_children(n)
        .filter(|c| out.boxes.contains_key(c))
        .find_map(|c| first_line(dom, out, c, depth + 1))
}

fn attr_int(dom: &Dom, n: DomId, name: &str) -> Option<i64> {
    dom.get_attribute(n, name)?.trim().parse().ok()
}

/// Lay out the marker of every list item in `out`.
pub(crate) fn lay_out<'s, S>(
    dom: &Dom,
    style_of: S,
    measure: &mut dyn TextMeasure,
    out: &mut LayoutTree,
) where
    S: Fn(DomId) -> &'s ComputedStyle + Copy,
{
    let is_item = |n: DomId| dom.node(n).is_element() && style_of(n).list_item;
    // the lists: the parents of laid-out items, each counted once
    let mut parents: Vec<DomId> = out
        .boxes
        .keys()
        .copied()
        .filter(|&n| is_item(n))
        .filter_map(|n| dom.parent(n))
        .collect();
    if parents.is_empty() {
        return;
    }
    parents.sort_unstable();
    parents.dedup();
    type Shape = (Rc<[GlyphRun]>, f32, f32, f32);
    let mut shaped: HashMap<(String, *const ComputedStyle), Shape> = HashMap::new();
    // shared by every bullet: an `Rc` of its own would be an allocation each
    let no_glyphs: Rc<[GlyphRun]> = Rc::from(Vec::new());
    let mut items: Vec<DomId> = Vec::new();
    for list in parents {
        items.clear();
        items.extend(
            dom.children(list)
                .filter(|&c| is_item(c) && out.boxes.contains_key(&c)),
        );
        let reversed = dom.get_attribute(list, ident::REVERSED).is_some();
        let mut n = attr_int(dom, list, ident::START).unwrap_or(if reversed {
            items.len() as i64
        } else {
            1
        });
        // the indent a bullet is centred in: on the right of a
        // right-to-left list (ADR-0202)
        let rtl = style_of(list).direction.is_rtl();
        let start = |e: rwg_geom::Edges| if rtl { e.right } else { e.left };
        let list_margin = out.boxes.get(&list).map_or(0.0, |b| start(b.margin));
        let list_padding = out.boxes.get(&list).map_or(0.0, |b| start(b.padding));
        for &li in &items {
            if let Some(v) = attr_int(dom, li, ident::VALUE) {
                n = v;
            }
            let cs = style_of(li);
            let kind = cs.inh().list_style_type;
            let b = out.boxes[&li];
            // an `inside` marker: where its line put its spacer - the
            // spacer's left edge, on the line's baseline (it's 0 high)
            let inside = if has_inside_marker(cs) {
                out.inline.get(&li).and_then(|il| {
                    il.atoms
                        .iter()
                        .find(|a| a.node.is_none() && a.key == INSIDE_MARKER)
                        .map(|a| (b.content_box.x + a.rect.x, b.content_box.y + a.rect.y))
                })
            } else {
                None
            };
            let line = first_line(dom, out, li, 0);
            if let Some(shape) = bullet(kind) {
                let d = bullet_size(cs);
                let (cx, cy) = if let Some((x, base)) = inside {
                    (x + d / 2.0, base - cs.font_size * 0.3)
                } else {
                    let indent = [start(b.margin), list_margin, list_padding]
                        .into_iter()
                        .find(|&w| w > 0.0)
                        .unwrap_or(0.0)
                        .max(10.0);
                    let cy = line.map_or(b.content_box.y + cs.font_size * 0.5, |(_, _, base)| {
                        base - cs.font_size * 0.3
                    });
                    let cx = if rtl {
                        b.border_box.right() + indent / 2.0
                    } else {
                        b.border_box.x - indent / 2.0
                    };
                    (cx, cy)
                };
                out.markers.insert(
                    li,
                    Marker {
                        shape,
                        text: String::new(),
                        rect: Rect::new(cx - d / 2.0, cy - d / 2.0, d, d),
                        ascent: 0.0,
                        runs: no_glyphs.clone(),
                    },
                );
            } else if let Some(text) = marker_text(kind, n) {
                let text = if rtl && kind == ListStyleType::DisclosureClosed {
                    "\u{25C2}".to_owned()
                } else {
                    text
                };
                let key = (text.clone(), cs as *const ComputedStyle);
                let (runs, width, ascent, descent) = shaped
                    .entry(key)
                    .or_insert_with(|| {
                        // `1.` reads `.1` in a right-to-left list (ADR-0202)
                        let s = if rtl {
                            measure.shape_dir(&text, cs, true)
                        } else {
                            measure.shape(&text, cs)
                        };
                        (s.runs.into(), s.width, s.ascent, s.descent)
                    })
                    .clone();
                let rect = if let Some((x, base)) = inside {
                    Rect::new(x, base - ascent, width, ascent + descent)
                } else {
                    let baseline = line.map_or(b.content_box.y + ascent, |(_, _, base)| base);
                    let x = if rtl {
                        b.border_box.right() + ascent / 2.0
                    } else {
                        b.border_box.x - ascent / 2.0 - width
                    };
                    Rect::new(x, baseline - ascent, width, ascent + descent)
                };
                out.markers.insert(
                    li,
                    Marker {
                        shape: MarkerShape::Text,
                        text,
                        rect,
                        ascent,
                        runs,
                    },
                );
            }
            n += if reversed { -1 } else { 1 };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_texts() {
        use ListStyleType as T;
        assert_eq!(marker_text(T::Decimal, 3).as_deref(), Some("3."));
        assert_eq!(
            marker_text(T::DecimalLeadingZero, 7).as_deref(),
            Some("07.")
        );
        assert_eq!(
            marker_text(T::DecimalLeadingZero, 12).as_deref(),
            Some("12.")
        );
        assert_eq!(marker_text(T::LowerAlpha, 1).as_deref(), Some("a."));
        assert_eq!(marker_text(T::LowerAlpha, 27).as_deref(), Some("aa."));
        assert_eq!(marker_text(T::UpperAlpha, 28).as_deref(), Some("AB."));
        assert_eq!(marker_text(T::LowerAlpha, 0).as_deref(), Some("0."));
        assert_eq!(
            marker_text(T::LowerRoman, 1994).as_deref(),
            Some("mcmxciv.")
        );
        assert_eq!(marker_text(T::UpperRoman, 4).as_deref(), Some("IV."));
        assert_eq!(marker_text(T::UpperRoman, 4000).as_deref(), Some("4000."));
        assert_eq!(marker_text(T::Disc, 9).as_deref(), Some("\u{2022}"));
        assert_eq!(marker_text(T::Circle, 9).as_deref(), Some("\u{25E6}"));
        assert_eq!(marker_text(T::Square, 9).as_deref(), Some("\u{25AA}"));
        assert_eq!(marker_text(T::None, 1), None);
    }
}
