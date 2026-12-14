//! Bidi for inline content (ADR-0202): the paragraph a line layout hands
//! to UAX #9, the items split where the embedding level changes, and the
//! visual order of a line's pieces.
//!
//! The levels come from the text backend ([`TextShaper::bidi_levels`]:
//! DirectWrite's analyzer on Windows). [`crude_levels`] is the portable
//! stand-in the crude shaper uses: strong letters, numbers after a
//! right-to-left letter, neutrals between two letters of one direction -
//! enough for tests, not the whole algorithm.
//!
//! The `bidi` feature turns it on; off, the line layout splits nothing and
//! a line keeps its logical order.
//!
//! A paragraph is the inline content's text with each atomic box as
//! U+FFFC, each `<br>` as U+2028 and each element's `unicode-bidi` as the
//! controls CSS maps it to ([`controls`]), which the line layout puts
//! around the element's content as [`InlineItem::Bidi`] marks.

use rwg_css::properties::UnicodeBidi;

use crate::TextShaper;
use crate::inline::InlineItem;

pub const LRE: char = '\u{202A}';
pub const RLE: char = '\u{202B}';
pub const PDF: char = '\u{202C}';
pub const LRO: char = '\u{202D}';
pub const RLO: char = '\u{202E}';
pub const LRI: char = '\u{2066}';
pub const RLI: char = '\u{2067}';
pub const FSI: char = '\u{2068}';
pub const PDI: char = '\u{2069}';

/// `c` is right-to-left (Hebrew, Arabic, Syriac, Thaana, N'Ko, Samaritan,
/// Mandaic, their presentation forms, the RTL historic blocks) or a mark
/// or control that can make text so.
pub fn is_rtl_char(c: char) -> bool {
    matches!(c as u32,
        0x0590..=0x08FF
        | 0xFB1D..=0xFDFF
        | 0xFE70..=0xFEFF
        | 0x10800..=0x10FFF
        | 0x1E800..=0x1EFFF
        | 0x200F
        | 0x202B
        | 0x202E
        | 0x2067)
}

/// Whether `text` has anything right-to-left in it: without, and in a
/// left-to-right block, a line needs no bidi at all.
pub fn needs_bidi(text: &str) -> bool {
    // every RTL character is past U+058F: its UTF-8 lead byte is 0xD6 or
    // more - skip ASCII and the Latin / Cyrillic / Greek two-byte range
    text.bytes().any(|b| b >= 0xD6) && text.chars().any(is_rtl_char)
}

/// The controls an element with `unicode-bidi: ub` and direction `rtl` opens
/// its content with and closes it with (CSS Writing Modes section 2.4.2). For
/// `plaintext`, `rtl` is its content's first strong letter's.
pub fn controls(ub: UnicodeBidi, rtl: bool) -> (&'static str, &'static str) {
    match (ub, rtl) {
        (UnicodeBidi::Normal, _) => ("", ""),
        (UnicodeBidi::Embed, false) => ("\u{202A}", "\u{202C}"),
        (UnicodeBidi::Embed, true) => ("\u{202B}", "\u{202C}"),
        (UnicodeBidi::Isolate, false) => ("\u{2066}", "\u{2069}"),
        (UnicodeBidi::Isolate, true) => ("\u{2067}", "\u{2069}"),
        (UnicodeBidi::BidiOverride, false) => ("\u{202D}", "\u{202C}"),
        (UnicodeBidi::BidiOverride, true) => ("\u{202E}", "\u{202C}"),
        (UnicodeBidi::IsolateOverride, false) => ("\u{2066}\u{202D}", "\u{202C}\u{2069}"),
        (UnicodeBidi::IsolateOverride, true) => ("\u{2067}\u{202E}", "\u{202C}\u{2069}"),
        // the caller has found its direction (`first_strong`)
        (UnicodeBidi::Plaintext, false) => ("\u{2066}", "\u{2069}"),
        (UnicodeBidi::Plaintext, true) => ("\u{2067}", "\u{2069}"),
    }
}

/// The direction of `text`'s first strong letter (outside isolates), if any -
/// a `plaintext` paragraph's base (UAX #9 P2, P3).
pub fn first_strong(text: &str) -> Option<bool> {
    let mut isolated = 0u32;
    for c in text.chars() {
        match c {
            LRI | RLI | FSI => isolated += 1,
            PDI => isolated = isolated.saturating_sub(1),
            _ if isolated > 0 => {}
            _ if is_strong_rtl(c) => return Some(true),
            _ if c.is_alphabetic() => return Some(false),
            _ => {}
        }
    }
    None
}

fn is_strong_rtl(c: char) -> bool {
    is_rtl_char(c)
        && !matches!(c, '\u{0610}'..='\u{061A}' | '\u{064B}'..='\u{065F}' | '\u{0660}'..='\u{0669}' | '\u{0591}'..='\u{05BD}')
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    L,
    R,
    /// a European or Arabic digit
    Num,
    /// whitespace, punctuation, symbols
    Neutral,
    /// a combining mark: its base's
    Mark,
}

fn class(c: char) -> Class {
    if c.is_ascii_digit() || ('\u{0660}'..='\u{0669}').contains(&c) {
        Class::Num
    } else if matches!(c, '\u{0300}'..='\u{036F}' | '\u{0591}'..='\u{05BD}' | '\u{064B}'..='\u{065F}')
    {
        Class::Mark
    } else if is_rtl_char(c) {
        Class::R
    } else if c.is_alphabetic() {
        Class::L
    } else {
        Class::Neutral
    }
}

/// An approximation of UAX #9's resolved level of every byte of `text`
/// (one paragraph; `rtl`: its base direction, `None` = its first strong
/// letter's). Embeddings, overrides and isolates nest; numbers after a
/// right-to-left letter read left to right inside it; a run of neutrals
/// takes the direction of the letters on both sides when they agree, else
/// the embedding's.
pub fn crude_levels(text: &str, rtl: Option<bool>) -> Vec<u8> {
    let base = u8::from(rtl.or_else(|| first_strong(text)).unwrap_or(false));
    // (level, override: Some(rtl))
    let mut stack: Vec<(u8, Option<bool>)> = vec![(base, None)];
    let next = |lev: u8, rtl: bool| {
        if rtl { (lev + 1) | 1 } else { (lev + 2) & !1 }
    };
    // per char: (byte len, embedding level, class)
    let mut chars: Vec<(usize, u8, Class)> = Vec::with_capacity(text.len());
    for c in text.chars() {
        let &(lev, ovr) = stack.last().expect("the base");
        let ctl = |rtl: bool, ovr: Option<bool>| (next(lev, rtl), ovr);
        match c {
            LRE | LRI => {
                chars.push((c.len_utf8(), lev, Class::Neutral));
                stack.push(ctl(false, None));
            }
            RLE | RLI => {
                chars.push((c.len_utf8(), lev, Class::Neutral));
                stack.push(ctl(true, None));
            }
            FSI => {
                chars.push((c.len_utf8(), lev, Class::Neutral));
                stack.push(ctl(false, None));
            }
            LRO => {
                chars.push((c.len_utf8(), lev, Class::Neutral));
                stack.push(ctl(false, Some(false)));
            }
            RLO => {
                chars.push((c.len_utf8(), lev, Class::Neutral));
                stack.push(ctl(true, Some(true)));
            }
            PDF | PDI => {
                if stack.len() > 1 {
                    stack.pop();
                }
                let lev = stack.last().expect("the base").0;
                chars.push((c.len_utf8(), lev, Class::Neutral));
            }
            _ => {
                let k = match ovr {
                    Some(true) => Class::R,
                    Some(false) => Class::L,
                    None => class(c),
                };
                chars.push((c.len_utf8(), lev, k));
            }
        }
    }
    // a combining mark takes its base's class
    let mut kinds: Vec<Class> = chars.iter().map(|c| c.2).collect();
    for i in 0..kinds.len() {
        if kinds[i] == Class::Mark {
            kinds[i] = if i > 0 { kinds[i - 1] } else { Class::Neutral };
        }
    }
    // neutrals between two strong (a number counts as R after R, else L)
    let dir_of = |i: usize, kinds: &[Class]| -> Option<bool> {
        match kinds[i] {
            Class::R => Some(true),
            Class::L => Some(false),
            Class::Num => {
                // the strong letter before it, in its embedding
                let lev = chars[i].1;
                let r = (0..i)
                    .rev()
                    .take_while(|&j| chars[j].1 == lev)
                    .find_map(|j| match kinds[j] {
                        Class::R => Some(true),
                        Class::L => Some(false),
                        _ => None,
                    });
                Some(r.unwrap_or(lev % 2 == 1))
            }
            _ => None,
        }
    };
    let n = chars.len();
    let mut out = Vec::with_capacity(text.len());
    for i in 0..n {
        let (len, lev, k) = chars[i];
        let emb_rtl = lev % 2 == 1;
        let level = match k {
            Class::L => {
                if emb_rtl {
                    lev + 1
                } else {
                    lev
                }
            }
            Class::R => {
                if emb_rtl {
                    lev
                } else {
                    lev + 1
                }
            }
            Class::Num => {
                // after R: a left-to-right number inside right-to-left text
                if dir_of(i, &kinds) == Some(true) || emb_rtl {
                    if emb_rtl { lev + 1 } else { lev + 2 }
                } else {
                    lev
                }
            }
            _ => {
                let same = |j: usize| chars[j].1 == lev;
                let before = (0..i)
                    .rev()
                    .take_while(|&j| same(j))
                    .find_map(|j| dir_of(j, &kinds));
                let after = (i + 1..n)
                    .take_while(|&j| same(j))
                    .find_map(|j| dir_of(j, &kinds));
                let d = match (before, after) {
                    (Some(a), Some(b)) if a == b => a,
                    _ => emb_rtl,
                };
                if d == emb_rtl { lev } else { lev + 1 }
            }
        };
        out.extend(std::iter::repeat_n(level, len));
    }
    out
}

/// The visual order of pieces at `levels` (UAX #9 L2): from the highest
/// level down to the lowest odd one, every run at that level or above is
/// reversed. Indices into `levels`, left to right.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let Some(&max) = levels.iter().max() else {
        return order;
    };
    let Some(min_odd) = levels.iter().copied().filter(|l| l % 2 == 1).min() else {
        return order;
    };
    let mut lev = max;
    while lev >= min_odd {
        let mut i = 0;
        while i < order.len() {
            if levels[order[i]] >= lev {
                let start = i;
                while i < order.len() && levels[order[i]] >= lev {
                    i += 1;
                }
                order[start..i].reverse();
            } else {
                i += 1;
            }
        }
        if lev == 0 {
            break;
        }
        lev -= 1;
    }
    order
}

/// The resolved level of every byte of `text`, a paragraph with base
/// direction `rtl`, its isolates (LRI / RLI / FSI ... PDI) resolved here: the
/// paragraph is analysed with each isolate as one neutral U+FFFC, and each
/// isolate's content as a paragraph of its own, raised to the isolate's
/// level (UAX #9 X5a-X6a, BD13). DirectWrite's analyzer reads isolate
/// controls as neutrals, which lets an isolated name pull the text around
/// it along; so they never reach it.
#[cfg(feature = "bidi")]
pub fn levels_isolated(text: &str, rtl: bool, shaper: &mut dyn TextShaper) -> Vec<u8> {
    // the top-level isolates: (initiator byte, content start, content
    // end, end past the PDI, content rtl)
    let mut isolates: Vec<(usize, usize, usize, usize, Option<bool>)> = Vec::new();
    let mut depth = 0u32;
    let mut open: Option<(usize, usize, Option<bool>)> = None;
    for (b, c) in text.char_indices() {
        match c {
            LRI | RLI | FSI => {
                if depth == 0 {
                    let dir = match c {
                        LRI => Some(false),
                        RLI => Some(true),
                        _ => None,
                    };
                    open = Some((b, b + c.len_utf8(), dir));
                }
                depth += 1;
            }
            PDI if depth > 0 => {
                depth -= 1;
                if depth == 0
                    && let Some((s, cs, dir)) = open.take()
                {
                    isolates.push((s, cs, b, b + c.len_utf8(), dir));
                }
            }
            _ => {}
        }
    }
    if let Some((s, cs, dir)) = open {
        isolates.push((s, cs, text.len(), text.len(), dir));
    }
    if isolates.is_empty() {
        return shaper.bidi_levels(text, Some(rtl));
    }
    // the outer paragraph: plain text, each isolate one U+FFFC
    let mut outer = String::with_capacity(text.len());
    // (outer start, text start, len) of each plain stretch; each isolate's
    // U+FFFC's outer byte
    let mut plain: Vec<(usize, usize, usize)> = Vec::new();
    let mut marks: Vec<usize> = Vec::new();
    let mut at = 0;
    for &(s, _, _, end, _) in &isolates {
        plain.push((outer.len(), at, s - at));
        outer.push_str(&text[at..s]);
        marks.push(outer.len());
        outer.push('\u{FFFC}');
        at = end;
    }
    plain.push((outer.len(), at, text.len() - at));
    outer.push_str(&text[at..]);
    let outer_levels = shaper.bidi_levels(&outer, Some(rtl));
    let mut out = vec![u8::from(rtl); text.len()];
    for &(o, t, len) in &plain {
        out[t..t + len].copy_from_slice(&outer_levels[o..o + len]);
    }
    let base = u8::from(rtl);
    for (&(s, cs, ce, end, dir), &m) in isolates.iter().zip(&marks) {
        // the controls: the level of the neutral standing in for them
        out[s..cs].fill(outer_levels[m]);
        out[ce..end].fill(outer_levels[m]);
        let content = &text[cs..ce];
        let inner_rtl = dir.or_else(|| first_strong(content)).unwrap_or(false);
        let level = if inner_rtl {
            (base + 1) | 1
        } else {
            (base + 2) & !1
        };
        let inner = levels_isolated(content, inner_rtl, shaper);
        for (o, l) in out[cs..ce].iter_mut().zip(inner) {
            *o = l - u8::from(inner_rtl) + level;
        }
    }
    out
}

/// Inline items split for bidi: each text piece of one level, with its
/// level and where it came from.
pub(crate) struct Split {
    pub items: Vec<InlineItem>,
    /// each new item's level
    pub levels: Vec<u8>,
    /// each new item's original item, and the byte its text starts at there
    pub orig: Vec<(u32, u32)>,
    /// each new item is under a `bidi-override`: its characters read in its
    /// level's direction, whatever theirs
    pub forced: Vec<bool>,
    /// the paragraph's base direction
    pub rtl: bool,
}

/// Without the `bidi` feature nothing is split: lines stay in logical
/// order.
#[cfg(not(feature = "bidi"))]
pub(crate) fn split(
    _items: &[InlineItem],
    _base: Option<bool>,
    _shaper: &mut dyn TextShaper,
) -> Option<Split> {
    None
}

/// Split `items` for bidi, or `None` when there's nothing right-to-left:
/// no right-to-left text, no `unicode-bidi` marks and a left-to-right base
/// (`base`: the block's direction; `None` = `plaintext`, by the text).
#[cfg(feature = "bidi")]
pub(crate) fn split(
    items: &[InlineItem],
    base: Option<bool>,
    shaper: &mut dyn TextShaper,
) -> Option<Split> {
    let rtl_inside = items.iter().any(|i| match i {
        InlineItem::Text { text, .. } => needs_bidi(text),
        InlineItem::Bidi { .. } => true,
        _ => false,
    });
    if !rtl_inside && base != Some(true) {
        return None;
    }
    let mut para = String::new();
    let mut starts = Vec::with_capacity(items.len());
    for it in items {
        starts.push(para.len());
        match it {
            InlineItem::Text { text, .. } => para.push_str(text),
            InlineItem::Atomic { .. } => para.push('\u{FFFC}'),
            InlineItem::Break { .. } => para.push('\u{2028}'),
            InlineItem::Bidi { marks } => para.push_str(marks),
            // no character: it reads at its content's level (ADR-0235)
            InlineItem::Edge { .. } | InlineItem::WordBreak => {}
        }
    }
    let rtl = base.or_else(|| first_strong(&para)).unwrap_or(false);
    let levels = levels_isolated(&para, rtl, shaper);
    // where an override is in force: embeddings and isolates nest, an
    // override's PDF ends it, a PDI everything up to its isolate
    let mut forced_at = vec![false; para.len()];
    let mut stack: Vec<(bool, bool)> = Vec::new(); // (forced, isolate)
    for (b, c) in para.char_indices() {
        match c {
            LRE | RLE => stack.push((false, false)),
            LRO | RLO => stack.push((true, false)),
            LRI | RLI | FSI => stack.push((false, true)),
            PDF => {
                if stack.last().is_some_and(|s| !s.1) {
                    stack.pop();
                }
            }
            PDI => {
                while let Some(s) = stack.pop() {
                    if s.1 {
                        break;
                    }
                }
            }
            _ => {}
        }
        let f = stack.last().is_some_and(|s| s.0);
        forced_at[b..b + c.len_utf8()].fill(f);
    }
    let level_at = |b: usize| levels.get(b).copied().unwrap_or(u8::from(rtl));
    let mut out = Split {
        items: Vec::with_capacity(items.len()),
        levels: Vec::with_capacity(items.len()),
        orig: Vec::with_capacity(items.len()),
        forced: Vec::with_capacity(items.len()),
        rtl,
    };
    for (ix, it) in items.iter().enumerate() {
        let at = starts[ix];
        match it {
            InlineItem::Text { text, style, node } => {
                // pieces of one level, cut on char boundaries
                let mut from = 0;
                let mut cur = None;
                for (b, _) in text.char_indices() {
                    let l = level_at(at + b);
                    match cur {
                        Some(c) if c != l => {
                            out.items.push(InlineItem::Text {
                                text: text[from..b].to_string(),
                                style: style.clone(),
                                node: *node,
                            });
                            out.levels.push(c);
                            out.orig.push((ix as u32, from as u32));
                            out.forced.push(forced_at[at + from]);
                            from = b;
                            cur = Some(l);
                        }
                        None => cur = Some(l),
                        _ => {}
                    }
                }
                if let Some(c) = cur {
                    out.items.push(InlineItem::Text {
                        text: text[from..].to_string(),
                        style: style.clone(),
                        node: *node,
                    });
                    out.levels.push(c);
                    out.orig.push((ix as u32, from as u32));
                    out.forced.push(forced_at[at + from]);
                }
            }
            InlineItem::Bidi { .. } => {}
            // an element's end reads at its content's level, not the next
            // character's (ADR-0235)
            InlineItem::Edge { start: false, .. } => {
                out.items.push(it.clone());
                out.levels.push(level_at(at.saturating_sub(1)));
                out.orig.push((ix as u32, 0));
                out.forced.push(false);
            }
            other => {
                out.items.push(other.clone());
                out.levels.push(level_at(at));
                out.orig.push((ix as u32, 0));
                out.forced.push(false);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lv(text: &str, rtl: bool) -> Vec<u8> {
        // one level per char, for reading
        let levels = crude_levels(text, Some(rtl));
        text.char_indices().map(|(b, _)| levels[b]).collect()
    }

    #[test]
    fn crude_levels_resolve_letters_numbers_and_neutrals() {
        assert_eq!(lv("ab cd", false), [0, 0, 0, 0, 0]);
        assert_eq!(lv("אב גד", false), [1, 1, 1, 1, 1]);
        assert_eq!(lv("ab אב cd", false), [0, 0, 0, 1, 1, 0, 0, 0]);
        // a number inside right-to-left text reads left to right
        assert_eq!(lv("אב 12", true), [1, 1, 1, 2, 2]);
        // in a right-to-left paragraph, a trailing period takes the base
        assert_eq!(lv("ab.", true), [2, 2, 1]);
        // an isolate keeps its content apart
        let iso = format!("אב {LRI}cd{PDI}");
        assert_eq!(lv(&iso, true), [1, 1, 1, 1, 2, 2, 1]);
        // an override
        let ovr = format!("{RLO}ab{PDF}");
        assert_eq!(lv(&ovr, false), [0, 1, 1, 0]);
    }

    /// An isolate keeps its content from the text around it: an Arabic
    /// name doesn't pull the colon and the number after it into its run.
    #[test]
    #[cfg(feature = "bidi")]
    fn isolates_are_analysed_apart() {
        let text = format!("as {RLI}\u{0645}\u{0631}{PDI}: 3 new");
        let levels = levels_isolated(&text, false, &mut crate::CrudeText);
        let per_char: Vec<u8> = text.char_indices().map(|(b, _)| levels[b]).collect();
        // "as " RLI م ر PDI ": 3 new"
        assert_eq!(&per_char[3..7], [0, 1, 1, 0]);
        assert!(per_char[7..].iter().all(|&l| l == 0), "{per_char:?}");
    }

    #[test]
    fn visual_order_reverses_runs_from_the_highest_level() {
        assert_eq!(visual_order(&[0, 0, 0]), [0, 1, 2]);
        assert_eq!(visual_order(&[1, 1, 1]), [2, 1, 0]);
        assert_eq!(visual_order(&[0, 1, 1, 0]), [0, 2, 1, 3]);
        // a number in right-to-left text keeps its own order
        assert_eq!(visual_order(&[1, 2, 2, 1]), [3, 1, 2, 0]);
    }

    #[test]
    fn first_strong_skips_isolates() {
        assert_eq!(first_strong("12 abc"), Some(false));
        assert_eq!(first_strong("12 אב"), Some(true));
        assert_eq!(first_strong(&format!("{LRI}abc{PDI} אב")), Some(true));
        assert_eq!(first_strong("12 ."), None);
    }
}
