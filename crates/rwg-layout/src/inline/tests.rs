use super::*;
use crate::CrudeText;
use rwg_css::properties::ComputedStyle;

fn style(font_size: f32) -> ComputedStyle {
    let mut s = ComputedStyle::initial();
    s.font_size = font_size;
    s
}
fn txt(t: &str, fs: f32) -> InlineItem {
    InlineItem::Text {
        text: t.into(),
        style: style(fs).into(),
        node: None,
    }
}

/// ADR-0141 section 3: every fragment names its item, the bytes of that
/// item's text it covers and its row; the rows are the line boxes;
/// `layout_inline_shaped` hands back each text item's shape.
#[test]
fn fragments_map_back_to_their_source_bytes() {
    let mut pre = style(10.0);
    pre.white_space = WhiteSpace::PreWrap;
    let pre = Rc::new(pre);
    let mut big = (*pre).clone();
    big.font_size = 20.0;
    let items = [
        InlineItem::Text {
            text: "aa bb ".into(),
            style: pre.clone(),
            node: None,
        },
        InlineItem::Text {
            text: "cc dd".into(),
            style: Rc::new(big),
            node: None,
        },
    ];
    // 5.2px per small char: "aa bb " is 31.2, "cc " another 31.2 at 20px
    let (il, shaped) = layout_inline_shaped(&items, Some(70.0), &mut CrudeText);
    assert_eq!(shaped.len(), 2);
    assert!(shaped.iter().all(Option::is_some));
    let spans: Vec<(u32, std::ops::Range<u32>, u32)> = il
        .fragments
        .iter()
        .map(|f| (f.item, f.src.clone(), f.row))
        .collect();
    assert_eq!(spans, [(0, 0..6, 0), (1, 0..3, 0), (1, 3..5, 1)]);
    assert_eq!(il.rows.len(), 2);
    // the 20px run sets the first row's height and baseline
    assert_eq!(il.rows[0].top, 0.0);
    assert!(il.rows[0].height >= 20.0);
    assert_eq!(il.rows[1].top, il.rows[0].height);
    assert!(il.rows[0].baseline > il.rows[0].top);
}

#[test]
fn wraps_and_stacks_lines() {
    let items = [txt("the quick brown fox jumps over the lazy dog", 16.0)];
    let one = layout_inline(&items, None, &mut CrudeText);
    let wrapped = layout_inline(&items, Some(80.0), &mut CrudeText);
    assert!(wrapped.size.w <= 81.0);
    assert!(wrapped.size.h > one.size.h);
    // every fragment stays within the width
    for f in &wrapped.fragments {
        assert!(f.rect.right() <= 81.0, "frag overflows: {:?}", f.rect);
    }
}

#[test]
fn fragments_carry_ascent_and_no_glyphs_under_crudetext() {
    // ADR-0040: every emitted fragment gets its run ascent (baseline maths
    // for the glyph path); CrudeText produces no glyph runs, so paint keeps
    // re-shaping the string.
    let l = layout_inline(&[txt("hi there", 20.0)], None, &mut CrudeText);
    assert!(!l.fragments.is_empty());
    for f in &l.fragments {
        assert!(f.runs.is_empty(), "CrudeText emits no glyph runs");
        assert!(
            (f.ascent - crate::crude_font_metrics(&style(20.0)).ascent).abs() < 1e-4,
            "fragment ascent = run ascent, got {}",
            f.ascent
        );
    }
}

#[test]
fn br_forces_a_line() {
    let items = [
        txt("a", 16.0),
        InlineItem::Break {
            style: style(16.0).into(),
        },
        txt("b", 16.0),
    ];
    let l = layout_inline(&items, Some(500.0), &mut CrudeText);
    // two lines: "a" then "b"
    assert_eq!(l.fragments.len(), 2);
    assert!(l.fragments[1].rect.y > l.fragments[0].rect.y);
    assert!((l.fragments[0].rect.x - l.fragments[1].rect.x).abs() < 0.01);
}

#[test]
fn run_boundary_without_whitespace_has_no_gap() {
    // `foo<code>bar</code>baz` - three runs, no source whitespace between
    // them: they must butt together, not gain a spurious space each side
    // (a `white-space:normal` token is always a wrap point, which used to
    // also insert a leading space).
    // distinct styles so the runs stay distinct fragments (like an inline
    // `<code>` with its own font between plain text)
    let joined = [txt("foo", 16.0), txt("bar", 20.0), txt("baz", 16.0)];
    let l = layout_inline(&joined, None, &mut CrudeText);
    assert_eq!(l.fragments.len(), 3);
    let end0 = l.fragments[0].rect.right();
    let end1 = l.fragments[1].rect.right();
    assert!(
        (l.fragments[1].rect.x - end0).abs() < 0.01,
        "gap after run 0: {} vs {}",
        l.fragments[1].rect.x,
        end0
    );
    assert!(
        (l.fragments[2].rect.x - end1).abs() < 0.01,
        "gap after run 1: {} vs {}",
        l.fragments[2].rect.x,
        end1
    );

    // but a run that *does* end with whitespace still yields one space
    let spaced = [txt("foo ", 16.0), txt("bar", 20.0)];
    let s = layout_inline(&spaced, None, &mut CrudeText);
    assert!(
        s.fragments[1].rect.x > s.fragments[0].rect.right() + 1.0,
        "expected a space between 'foo ' and 'bar'"
    );

    // the real case: `value = "<b>kitten</b>"` - a run ending in a
    // non-space token (`"`), then a styled run, then `"` again
    let q = [
        txt("value = \"", 16.0),
        txt("kitten", 20.0),
        txt("\"", 16.0),
    ];
    let ql = layout_inline(&q, None, &mut CrudeText);
    assert_eq!(ql.fragments.len(), 3, "{:?}", ql.fragments);
    assert!(
        (ql.fragments[1].rect.x - ql.fragments[0].rect.right()).abs() < 0.01,
        "gap before 'kitten': {} vs {}",
        ql.fragments[1].rect.x,
        ql.fragments[0].rect.right()
    );
    assert!(
        (ql.fragments[2].rect.x - ql.fragments[1].rect.right()).abs() < 0.01,
        "gap before closing quote: {} vs {}",
        ql.fragments[2].rect.x,
        ql.fragments[1].rect.right()
    );
}

#[test]
fn mixed_styles_keep_their_own() {
    let items = [txt("small ", 10.0), txt("BIG", 30.0)];
    let l = layout_inline(&items, Some(500.0), &mut CrudeText);
    assert_eq!(l.fragments.len(), 2);
    assert_eq!(l.fragments[0].style.font_size, 10.0);
    assert_eq!(l.fragments[1].style.font_size, 30.0);
    // baseline-aligned: the big run sits higher (smaller y) than the small
    assert!(l.fragments[1].rect.y <= l.fragments[0].rect.y + 0.01);
    // line height driven by the bigger font
    assert!(l.size.h >= 30.0);
}

#[test]
fn text_align_center_shifts_the_line() {
    let items = [txt("hi", 16.0)];
    let mut centered = style(16.0);
    centered.text_align = TextAlign::Center;
    let items_c = [InlineItem::Text {
        text: "hi".into(),
        style: centered.into(),
        node: None,
    }];
    let left = layout_inline(&items, Some(200.0), &mut CrudeText);
    let mid = layout_inline(&items_c, Some(200.0), &mut CrudeText);
    assert!(left.fragments[0].rect.x < 1.0);
    assert!(mid.fragments[0].rect.x > 50.0);
}

#[test]
fn min_content_is_the_longest_word() {
    let items = [txt("i longestwordhere x", 16.0)];
    let mc = layout_inline(&items, Some(0.0), &mut CrudeText);
    let full = layout_inline(&items, None, &mut CrudeText);
    let word = layout_inline(&[txt("longestwordhere", 16.0)], None, &mut CrudeText);
    assert!(mc.size.w < full.size.w);
    assert!((mc.size.w - word.size.w).abs() < 1.0);
}

#[test]
fn pre_keeps_newlines_and_spaces() {
    let mut s = style(16.0);
    s.white_space = WhiteSpace::Pre;
    let items = [InlineItem::Text {
        text: "a  b\nc".into(),
        style: s.into(),
        node: None,
    }];
    let l = layout_inline(&items, Some(1000.0), &mut CrudeText);
    // two rows
    let rows: std::collections::BTreeSet<i32> =
        l.fragments.iter().map(|f| f.rect.y as i32).collect();
    assert_eq!(rows.len(), 2);
}

#[test]
fn words_are_spaced_by_the_shaped_space_advance() {
    // regression: `hello` GUI button once rendered "Clicked5times". Under
    // shape-once the space is a real cluster with a real advance - there is
    // no `space_w` floor.
    let spaced = layout_inline(&[txt("Clicked 5 times", 16.0)], None, &mut CrudeText);
    let joined = layout_inline(&[txt("Clicked5times", 16.0)], None, &mut CrudeText);
    assert_eq!(spaced.fragments.len(), 1);
    assert_eq!(spaced.fragments[0].text, "Clicked 5 times");
    let adv = 16.0 * 0.52;
    assert!(
        (spaced.size.w - 15.0 * adv).abs() < 0.5,
        "{}",
        spaced.size.w
    );
    assert!(
        (joined.size.w - 13.0 * adv).abs() < 0.5,
        "{}",
        joined.size.w
    );
}

#[test]
fn shaped_boundary_space_width_is_the_space_node_style_not_the_next_run() {
    // `a<b style=20> </b><sub style=12>b` - the space is its own 20px run.
    // Its width must come from *that* run's shaping, not the 12px `b` run.
    let run = |t: &str, fs| InlineItem::Text {
        text: t.into(),
        style: style(fs).into(),
        node: None,
    };
    let l = layout_inline(
        &[run("a", 20.0), run(" ", 20.0), run("b", 12.0)],
        None,
        &mut CrudeText,
    );
    assert_eq!(l.fragments.len(), 2, "{:?}", l.fragments);
    let a_end = l.fragments[0].rect.right();
    let b_x = l.fragments[1].rect.x;
    assert!(
        (b_x - a_end - 20.0 * 0.52).abs() < 0.01,
        "the gap is one 20px space ({}), not 12px",
        b_x - a_end
    );
}

/// Gives `\n` **zero** advance (what real shapers - DirectWrite
/// included - commonly do for a raw newline) while every other
/// character, spaces included, gets `CrudeText`'s normal non-zero
/// advance. Pins the bug class `space_width` fixes: measuring the
/// *literal* boundary whitespace character instead of a canonical space
/// silently drops the inter-word gap whenever that character happens to
/// be `\n` - exactly the "one tag per line" HTML boundary `text\n
/// <b>...`, which `CrudeText`'s uniform-width model can never catch
/// (every character, `\n` included, has the same non-zero width there).
struct ZeroWidthNewline;
impl crate::FontMetricsProvider for ZeroWidthNewline {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        crate::crude_font_metrics(style)
    }
}
impl TextShaper for ZeroWidthNewline {
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        let adv = style.font_size.max(1.0) * 0.52;
        let mut clusters = Vec::with_capacity(text.len());
        let mut width = 0.0f32;
        for (i, c) in text.char_indices() {
            let a = if c == '\n' { 0.0 } else { adv };
            clusters.push(crate::Cluster {
                start: i as u32,
                advance: a,
            });
            width += a;
        }
        let fm = crate::crude_font_metrics(style);
        Shaped {
            width,
            text_len: text.len() as u32,
            clusters,
            runs: Vec::new(),
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            #[cfg(feature = "bidi")]
            visual: None,
        }
    }
}

#[test]
fn newline_led_run_boundary_still_gets_a_space_even_when_newline_shapes_to_zero() {
    // `<p>hello,\n  <code>world</code></p>` - the extremely common "one
    // tag per line" HTML source style. Distinct font sizes so the two
    // runs stay separate fragments (not `merge_fragments`d).
    let items = [txt("hello,\n  ", 16.0), txt("world", 20.0)];
    let l = layout_inline(&items, None, &mut ZeroWidthNewline);
    assert_eq!(l.fragments.len(), 2, "{:?}", l.fragments);
    let gap = l.fragments[1].rect.x - l.fragments[0].rect.right();
    assert!(
        gap > 1.0,
        "expected a real space between the runs, got a {gap}px gap \
         (the boundary's first whitespace char is '\\n', which this \
         shaper gives zero width - the gap must come from a canonical \
         space, not that literal character)"
    );
}

/// Gives `\n` a **real, oversized** advance - what real `DWRITE_CLUSTER_
/// METRICS` actually reports for a bare newline in practice (its
/// `isNewline` cluster still carries a nonzero, font-dependent width;
/// `ZeroWidthNewline` above tests the *other* shaper behavior, which
/// turned out not to be the one DirectWrite exhibits). Pins the opposite
/// failure mode: taking the newline's own advance at face value (it
/// clears `boundary_space_width`'s `0.01` noise floor, so the old code
/// used it directly) renders a visibly oversized gap - exactly the
/// "moves    the window" artifact reported live from
/// `examples/titlebar` (`<p>` text wrapped over several indented source
/// lines, `\n` immediately followed by the next line's leading spaces).
struct FatNewline;
impl crate::FontMetricsProvider for FatNewline {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        crate::crude_font_metrics(style)
    }
}
impl TextShaper for FatNewline {
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        let adv = style.font_size.max(1.0) * 0.52;
        let mut clusters = Vec::with_capacity(text.len());
        let mut width = 0.0f32;
        for (i, c) in text.char_indices() {
            let a = if c == '\n' { adv * 4.0 } else { adv };
            clusters.push(crate::Cluster {
                start: i as u32,
                advance: a,
            });
            width += a;
        }
        let fm = crate::crude_font_metrics(style);
        Shaped {
            width,
            text_len: text.len() as u32,
            clusters,
            runs: Vec::new(),
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            #[cfg(feature = "bidi")]
            visual: None,
        }
    }
}

#[test]
fn newline_run_boundary_ignores_an_oversized_newline_advance() {
    let items = [txt("hello,\n  ", 16.0), txt("world", 20.0)];
    let l = layout_inline(&items, None, &mut FatNewline);
    assert_eq!(l.fragments.len(), 2, "{:?}", l.fragments);
    let gap = l.fragments[1].rect.x - l.fragments[0].rect.right();
    let one_space = 16.0f32 * 0.52; // FatNewline's *canonical* space, first run's font-size
    assert!(
        (gap - one_space).abs() < 0.5,
        "expected exactly one canonical space ({one_space}px), got {gap}px \
         - the boundary's '\\n' has a 4x-inflated advance in this shaper, \
         which must not be taken at face value just because it's nonzero"
    );
}

#[test]
fn interior_newline_plus_indentation_still_collapses_to_one_space() {
    // The actual shape of the reported bug: no tag boundary at all, a
    // *single* text node whose HTML source wraps across indented lines
    // (`"...moves\n    the window..."`, four spaces of Rust-source
    // indentation carried straight into the text content) - an interior
    // gap between two tokens of the *same* run, not a trailing/leading
    // run-boundary gap.
    let with_wrap = [txt("moves\n    the", 16.0)];
    let plain = [txt("moves the", 16.0)];
    let a = layout_inline(&with_wrap, None, &mut FatNewline);
    let b = layout_inline(&plain, None, &mut FatNewline);
    assert!(
        (a.size.w - b.size.w).abs() < 0.5,
        "\"moves\\n    the\" ({}px) should collapse to the same width as \
         \"moves the\" ({}px) - got a gap {}px wider, i.e. the interior \
         '\\n' before the indentation spaces was measured at its own \
         (4x-inflated) advance instead of falling back to one canonical \
         space",
        a.size.w,
        b.size.w,
        a.size.w - b.size.w
    );
}

/// Like [`FatNewline`], but also populates `Shaped::runs` (one glyph per
/// `char`, `advance` matching its `Cluster`) - the real DirectWrite
/// backend always does this (ADR-0040); `FatNewline`'s empty `runs`
/// meant every test above it only ever exercised `Shaped::width`/
/// `caret_x` (the *layout* numbers), never [`Shaped::slice_runs`] (the
/// *paint* path) - which is where the live bug actually was: `flush`
/// used to slice a coalesced multi-token fragment's glyphs in one shot
/// across its *whole* byte range, replaying whatever raw advance the
/// shaper gave each literal whitespace byte in between (here, `\n`'s 4x
/// one and every indentation space's own real one) instead of the one
/// collapsed-space gap the layout above it had already worked out.
struct FatNewlineGlyphs;
impl crate::FontMetricsProvider for FatNewlineGlyphs {
    fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
        crate::crude_font_metrics(style)
    }
}
impl TextShaper for FatNewlineGlyphs {
    fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
        let adv = style.font_size.max(1.0) * 0.52;
        let mut clusters = Vec::with_capacity(text.len());
        let mut glyphs = Vec::with_capacity(text.len());
        let mut width = 0.0f32;
        for (i, c) in text.char_indices() {
            let a = if c == '\n' { adv * 4.0 } else { adv };
            clusters.push(crate::Cluster {
                start: i as u32,
                advance: a,
            });
            glyphs.push(rwg_gfx::Glyph {
                id: c as u16,
                advance: a,
                dx: 0.0,
                dy: 0.0,
                cluster: i as u32,
            });
            width += a;
        }
        let fm = crate::crude_font_metrics(style);
        Shaped {
            width,
            text_len: text.len() as u32,
            clusters,
            runs: vec![GlyphRun {
                face: rwg_gfx::FontFace(std::sync::Arc::new(())),
                em: style.font_size,
                glyphs,
            }],
            ascent: fm.ascent,
            descent: fm.descent,
            line_gap: fm.line_gap,
            #[cfg(feature = "bidi")]
            visual: None,
        }
    }
}

/// The actual painted glyphs for a coalesced fragment (ADR-0040's
/// `slice_runs` path) must total the fragment's own layout width, not
/// whatever raw advance the shaper gave the collapsed-whitespace bytes
/// in between - `interior_newline_plus_indentation_still_collapses_to_
/// one_space` above already pinned the *layout* number; this pins the
/// *paint* one, which a bug in `flush`'s glyph-slicing left wrong even
/// after that fix (a single `slice_runs(ts0, te)` across the whole
/// coalesced span replays every raw whitespace byte's own advance
/// "for free").
#[test]
fn coalesced_fragment_glyphs_total_the_layout_width_not_the_raw_gap() {
    let items = [txt("moves\n    the window", 16.0)];
    let l = layout_inline(&items, None, &mut FatNewlineGlyphs);
    assert_eq!(l.fragments.len(), 1, "{:?}", l.fragments);
    let f = &l.fragments[0];
    assert_eq!(f.runs.len(), 1);
    assert_eq!(
        f.runs[0]
            .glyphs
            .iter()
            .map(|g| g.cluster)
            .collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 10, 11, 12, 14, 15, 16, 17, 18, 19]
    );
    let painted: f32 = f
        .runs
        .iter()
        .flat_map(|r| r.glyphs.iter())
        .map(|g| g.advance)
        .sum();
    assert!(
        (painted - f.rect.w).abs() < 0.5,
        "painted glyph advances sum to {painted}px but the fragment's own \
         layout width is {}px - the interior '\\n    ' gap's raw \
         (4x-inflated newline + 4 real space glyphs) advance leaked into \
         the painted glyphs instead of collapsing to one space",
        f.rect.w
    );
}

#[test]
fn joined_text_preserves_fallback_fonts_and_source_offsets() {
    struct TwoFonts;
    impl crate::FontMetricsProvider for TwoFonts {
        fn font_metrics(&mut self, style: &ComputedStyle) -> FontMetrics {
            crate::crude_font_metrics(style)
        }
    }
    impl TextShaper for TwoFonts {
        fn shape(&mut self, text: &str, style: &ComputedStyle) -> Shaped {
            let mut s = FatNewlineGlyphs.shape(text, style);
            if text == "ab cd" {
                let glyphs = s.runs[0].glyphs.split_off(1);
                s.runs.push(GlyphRun {
                    face: rwg_gfx::FontFace(std::sync::Arc::new(())),
                    em: style.font_size,
                    glyphs,
                });
            }
            s
        }
    }
    let (layout, shaped) = layout_inline_shaped(&[txt("ab cd", 16.)], None, &mut TwoFonts);
    let source = &shaped[0].as_ref().unwrap().runs;
    let fragment = &layout.fragments[0];
    assert_eq!(fragment.text, "ab cd");
    let glyphs: Vec<_> = fragment
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.cluster, &run.face)))
        .collect();
    assert_eq!(
        glyphs,
        [
            (0, &source[0].face),
            (1, &source[1].face),
            (3, &source[1].face),
            (4, &source[1].face)
        ]
    );
}

/// The exact live failure mode reported from `examples/titlebar`
/// (`main.rs`'s `<p>`, `"...three plain <code>div</code> tabs..."`):
/// an inflated interior gap earlier in one coalesced fragment drifts
/// every later glyph in *that* fragment rightward in the painted output
/// (even though its own `rect` is sized correctly), so by the time the
/// *next*, independently-and-correctly-positioned fragment (a different
/// run/style - `<code>`, not coalesced with the paragraph text) starts
/// painting, the drifted glyphs are still under way and get painted
/// over - visually swallowing a glyph and any inter-word space
/// (`"plain"` + `"div"` rendered as `"plaidiv"`, no gap and the `n`
/// gone). Confirmed live via `RWG_WIN_DEBUG=1`: the "plain" fragment's
/// own last glyph painted past where the "div" fragment's origin began.
#[test]
fn drifted_glyphs_from_an_earlier_inflated_gap_do_not_overlap_the_next_fragment() {
    // ":\n    a plain" mirrors the real boundary: a run starting right
    // after a cross-run boundary (no leading space of its own), then an
    // interior "\n    " gap before its last token - the same shape as
    // "...living inside <title>:\n    a drag-marked ... plain ".
    let items = [
        txt(":\n    a plain ", 16.0),
        InlineItem::Text {
            text: "div".into(),
            style: style(20.0).into(), // a different style => not coalesced
            node: None,
        },
    ];
    let l = layout_inline(&items, None, &mut FatNewlineGlyphs);
    assert_eq!(l.fragments.len(), 2, "{:?}", l.fragments);
    let first = &l.fragments[0];
    let painted_end: f32 = first.rect.x
        + first
            .runs
            .iter()
            .flat_map(|r| r.glyphs.iter())
            .map(|g| g.advance)
            .sum::<f32>();
    let second_start = l.fragments[1].rect.x;
    assert!(
        painted_end <= second_start + 0.5,
        "the first fragment's own painted glyphs end at {painted_end}px, \
         at or past the second (independent) fragment's start at \
         {second_start}px - the first fragment's interior inflated gap \
         drifted its later glyphs into the next fragment, exactly the \
         live \"plaidiv\" glyph-swallowing bug"
    );
}

#[test]
fn shaped_collapses_repeated_spaces_to_one() {
    let l = layout_inline(&[txt("a   b", 16.0)], None, &mut CrudeText);
    assert_eq!(l.fragments.len(), 1);
    assert_eq!(l.fragments[0].text, "a b");
    // "a" + one space + "b" = 3 advances
    assert!((l.size.w - 3.0 * 16.0 * 0.52).abs() < 0.01, "{}", l.size.w);
}

#[test]
fn overflow_wrap_needs_a_line_that_wraps() {
    // (`overflow-wrap` doesn't apply to a line that doesn't wrap)
    let mut s = style(16.0);
    s.white_space = WhiteSpace::Nowrap;
    s.inh_mut().overflow_wrap = rwg_css::properties::OverflowWrap::Anywhere;
    let items = [InlineItem::Text {
        text: "abcdefghijklmnop".into(),
        style: s.into(),
        node: None,
    }];
    let l = layout_inline(&items, Some(20.0), &mut CrudeText);
    assert!(l.size.w > 20.0);
}

fn cut_style(
    ow: rwg_css::properties::OverflowWrap,
    wb: rwg_css::properties::WordBreak,
) -> Rc<ComputedStyle> {
    let mut s = style(16.0);
    s.inh_mut().overflow_wrap = ow;
    s.inh_mut().word_break = wb;
    s.into()
}

/// Each line's text (fragments on the same row joined).
fn lines_of(l: &InlineLayout) -> Vec<String> {
    let mut rows: std::collections::BTreeMap<i32, String> = Default::default();
    for f in &l.fragments {
        rows.entry(f.rect.y as i32).or_default().push_str(&f.text);
    }
    rows.into_values().collect()
}

/// ADR-0147: a word that fits no line is cut between clusters
/// (`overflow-wrap: break-word` / `anywhere`); `word-break: break-all`
/// cuts wherever the line is full; min-content follows `anywhere` and
/// `break-all` down to one character.
#[test]
fn long_words_are_cut_by_overflow_wrap_and_word_break() {
    use rwg_css::properties::{OverflowWrap as O, WordBreak as W};
    let ch = layout_inline(&[txt("a", 16.0)], None, &mut CrudeText)
        .size
        .w;
    let width = ch * 6.0 + 0.5; // six characters a line
    let text = "ab cdefghijklmnopq";
    let lay = |o, w| {
        let items = [InlineItem::Text {
            text: text.into(),
            style: cut_style(o, w),
            node: None,
        }];
        layout_inline(&items, Some(width), &mut CrudeText)
    };
    // normal: the long word overflows its own line
    let l = lay(O::Normal, W::Normal);
    assert_eq!(lines_of(&l), ["ab", "cdefghijklmnopq"]);
    assert!(l.size.w > width);
    // break-word / anywhere: to a fresh line first, then cut
    for o in [O::BreakWord, O::Anywhere] {
        let l = lay(o, W::Normal);
        assert_eq!(lines_of(&l), ["ab", "cdefgh", "ijklmn", "opq"], "{o:?}");
        assert!(l.size.w <= width);
        for f in &l.fragments {
            assert!(f.rect.right() <= width + 0.01, "{:?}", f.rect);
        }
    }
    // word-break: break-word is break-word with anywhere's min-content
    assert_eq!(
        lines_of(&lay(O::Normal, W::BreakWord)),
        ["ab", "cdefgh", "ijklmn", "opq"]
    );
    // break-all: the first line fills up
    assert_eq!(
        lines_of(&lay(O::Normal, W::BreakAll)),
        ["ab cde", "fghijk", "lmnopq"]
    );
    // the fragments still map back to their bytes
    let l = lay(O::Anywhere, W::Normal);
    let srcs: Vec<_> = l.fragments.iter().map(|f| f.src.clone()).collect();
    assert_eq!(srcs, [0..2, 3..9, 9..15, 15..18]);

    // min-content: one character for anywhere / break-all, the longest
    // word for break-word
    let min = |o, w| {
        let items = [InlineItem::Text {
            text: text.into(),
            style: cut_style(o, w),
            node: None,
        }];
        measure_inline(&items, Some(0.0), &mut CrudeText).w
    };
    assert!((min(O::Anywhere, W::Normal) - ch).abs() < 0.01);
    assert!((min(O::Normal, W::BreakAll) - ch).abs() < 0.01);
    assert!((min(O::BreakWord, W::Normal) - ch * 15.0).abs() < 0.01);
}

/// ADR-0148: a preserved tab reaches the next tab stop, `tab-size`
/// spaces (or px) apart, measured from the line's start; a stop closer
/// than half a space is skipped. A tab is a fragment of its own.
#[test]
fn tabs_reach_the_next_tab_stop() {
    use rwg_css::properties::TabSize;
    let ch = layout_inline(&[txt("a", 16.0)], None, &mut CrudeText)
        .size
        .w;
    let lay = |t: &str, ws: WhiteSpace, tab: TabSize| {
        let mut s = style(16.0);
        s.white_space = ws;
        s.inh_mut().tab_size = tab;
        let items = [InlineItem::Text {
            text: t.into(),
            style: s.into(),
            node: None,
        }];
        layout_inline(&items, None, &mut CrudeText)
    };
    let x_of = |l: &InlineLayout, text: &str| {
        l.fragments
            .iter()
            .find(|f| f.text == text)
            .map(|f| f.rect.x)
            .unwrap()
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    for ws in [WhiteSpace::Pre, WhiteSpace::PreWrap] {
        let four = TabSize::Spaces(4.0);
        assert!(near(x_of(&lay("a\tb", ws, four), "b"), 4.0 * ch), "{ws:?}");
        assert!(near(x_of(&lay("abc\tb", ws, four), "b"), 4.0 * ch));
        assert!(near(x_of(&lay("abcd\tb", ws, four), "b"), 8.0 * ch));
        assert!(near(x_of(&lay("\t\tb", ws, four), "b"), 8.0 * ch));
        // the default: 8
        assert!(near(
            x_of(&lay("a\tb", ws, TabSize::Spaces(8.0)), "b"),
            8.0 * ch
        ));
        // in px; a stop less than half a space away is skipped
        let px = TabSize::Px(ch * 3.2);
        assert!(near(x_of(&lay("abc\tb", ws, px), "b"), ch * 6.4));
        // fragments: the tab apart from its neighbours
        let l = lay("ab\tcd", ws, four);
        let texts: Vec<&str> = l.fragments.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(texts, ["ab", "\t", "cd"], "{ws:?}");
        assert!(near(l.fragments[1].rect.w, 2.0 * ch));
    }
    // collapsed whitespace: a tab is just a space
    let l = lay("a\tb", WhiteSpace::Normal, TabSize::Spaces(4.0));
    assert!(near(l.size.w, 3.0 * ch));
}

/// `pre-wrap`'s trailing spaces hang: a word that fits without them
/// isn't cut for them.
#[test]
fn pre_wrap_cuts_long_words_and_lets_spaces_hang() {
    use rwg_css::properties::OverflowWrap as O;
    let ch = layout_inline(&[txt("a", 16.0)], None, &mut CrudeText)
        .size
        .w;
    let mut s = style(16.0);
    s.white_space = WhiteSpace::PreWrap;
    s.inh_mut().overflow_wrap = O::BreakWord;
    let items = [InlineItem::Text {
        text: "abcdef abcdefghijk".into(),
        style: s.into(),
        node: None,
    }];
    let l = layout_inline(&items, Some(ch * 6.0 + 0.5), &mut CrudeText);
    let lines = lines_of(&l);
    assert_eq!(
        lines.first().map(|s| s.trim_end()),
        Some("abcdef"),
        "{lines:?}"
    );
    assert_eq!(lines[1..], ["abcdef", "ghijk"], "{lines:?}");
}

#[test]
fn nowrap_stays_on_one_line() {
    let mut s = style(16.0);
    s.white_space = WhiteSpace::Nowrap;
    let items = [InlineItem::Text {
        text: "one two three four five".into(),
        style: s.into(),
        node: None,
    }];
    let l = layout_inline(&items, Some(10.0), &mut CrudeText);
    let rows: std::collections::BTreeSet<i32> =
        l.fragments.iter().map(|f| f.rect.y as i32).collect();
    assert_eq!(rows.len(), 1);
    assert!(l.size.w > 10.0); // overflows rather than wrapping
}

#[test]
fn measure_matches_layout_size() {
    let items = [txt("some words here to measure", 16.0)];
    for avail in [None, Some(60.0), Some(0.0)] {
        let m = measure_inline(&items, avail, &mut CrudeText);
        let l = layout_inline(&items, avail, &mut CrudeText);
        assert!((m.w - l.size.w).abs() < 0.5, "{avail:?}");
        assert!((m.h - l.size.h).abs() < 0.5, "{avail:?}");
    }
}

#[test]
fn measured_lines_align_in_the_rounded_box_in_both_directions() {
    let items = [txt("ab cd", 10.0)];
    for wrap_width in [19.8, 20.25] {
        for rtl in [false, true] {
            for align in [TextAlign::Center, TextAlign::Right, TextAlign::Start] {
                let measured =
                    measure_inline_baseline(&items, Some(wrap_width), &mut CrudeText, Some(rtl)).0;
                let il = layout_inline_in_measured_box(
                    &items,
                    wrap_width,
                    20.0,
                    &mut CrudeText,
                    Some(rtl),
                    Some(align),
                );
                assert_eq!(il.size, measured);
                assert!(il.fragments.iter().any(|f| f.row == 1));
                for f in &il.fragments {
                    let factor = match align {
                        TextAlign::Center => 0.5,
                        TextAlign::Right => 1.0,
                        TextAlign::Start if rtl => 1.0,
                        _ => 0.0,
                    };
                    assert!(
                        (f.rect.x - (20.0 - f.rect.w) * factor).abs() < 0.001,
                        "wrap={wrap_width}, rtl={rtl}, align={align:?}, fragment={f:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn empty_and_break_only_runs() {
    // a lone <br> still yields one (empty) line with the run's height
    let items = [InlineItem::Break {
        style: style(20.0).into(),
    }];
    let l = layout_inline(&items, Some(100.0), &mut CrudeText);
    assert!(l.size.h >= 20.0);
    // an empty text run produces no fragments and zero size
    let e = layout_inline(&[txt("", 16.0)], Some(100.0), &mut CrudeText);
    assert!(e.fragments.is_empty());
}

fn valigned(t: &str, fs: f32, va: VerticalAlign) -> InlineItem {
    let mut s = style(fs);
    s.rare_mut().vertical_align = va;
    InlineItem::Text {
        text: t.into(),
        style: s.into(),
        node: None,
    }
}

#[test]
fn vertical_align_super_raises_run_and_grows_line_box() {
    let sup = [
        txt("base ", 16.0),
        valigned("hi", 16.0, VerticalAlign::Super),
    ];
    let flat = [txt("base ", 16.0), txt("hi", 16.0)];
    let l = layout_inline(&sup, Some(500.0), &mut CrudeText);
    let f = layout_inline(&flat, Some(500.0), &mut CrudeText);
    assert_eq!(l.fragments.len(), 2);
    // the superscript run sits higher (smaller y) than its baseline neighbour
    assert!(
        l.fragments[1].rect.y < l.fragments[0].rect.y - 1.0,
        "super not raised: {:?}",
        (l.fragments[0].rect.y, l.fragments[1].rect.y)
    );
    // and the raised run makes the line box taller
    assert!(l.size.h > f.size.h, "{} !> {}", l.size.h, f.size.h);
}

#[test]
fn vertical_align_sub_drops_below_the_baseline() {
    let items = [txt("x ", 16.0), valigned("2", 16.0, VerticalAlign::Sub)];
    let l = layout_inline(&items, Some(500.0), &mut CrudeText);
    assert!(l.fragments[1].rect.y > l.fragments[0].rect.y + 0.5);
}

/// `middle` puts a box's middle half an x-height above the baseline,
/// `cap-middle` half a cap height (ADR-0269): a 16px icon by 15px text
/// hangs 4.25px below the baseline, or 2.75px.
#[test]
fn vertical_align_cap_middle_centres_a_box_on_the_capitals() {
    let bottom_below_baseline = |va| {
        let mut s = style(15.0);
        s.rare_mut().vertical_align = va;
        let items = [
            txt("Checks ", 15.0),
            InlineItem::Atomic {
                size: Size::new(16.0, 16.0),
                baseline: None,
                style: s.into(),
                node: None,
                key: 0,
            },
        ];
        let l = layout_inline(&items, Some(500.0), &mut CrudeText);
        l.atoms[0].rect.bottom() - l.first_baseline.unwrap()
    };
    let middle = bottom_below_baseline(VerticalAlign::Middle);
    let caps = bottom_below_baseline(VerticalAlign::CapMiddle);
    assert!((middle - 4.25).abs() < 0.01, "{middle}");
    assert!((caps - 2.75).abs() < 0.01, "{caps}");
}

#[test]
fn text_indent_insets_only_the_first_line() {
    let mut s = style(16.0);
    s.inh_mut().text_indent = 30.0;
    let items = [InlineItem::Text {
        text: "one two three four five six seven eight nine ten".into(),
        style: s.into(),
        node: None,
    }];
    let l = layout_inline(&items, Some(120.0), &mut CrudeText);
    use std::collections::BTreeMap;
    let mut rows: BTreeMap<i32, f32> = BTreeMap::new();
    for f in &l.fragments {
        let e = rows.entry(f.rect.y as i32).or_insert(f32::MAX);
        *e = e.min(f.rect.x);
    }
    let xs: Vec<f32> = rows.values().copied().collect();
    assert!(xs.len() >= 2, "expected the text to wrap");
    assert!(xs[0] >= 29.0, "first line not indented: {}", xs[0]);
    assert!(xs[1] < 1.0, "later lines must be flush: {}", xs[1]);
    // min-content ignores the indent (it must report the longest word)
    let mc = measure_inline(&items, Some(0.0), &mut CrudeText);
    let plain = measure_inline(&[txt("seven", 16.0)], None, &mut CrudeText);
    assert!((mc.w - plain.w).abs() < 1.0, "{} vs {}", mc.w, plain.w);
}

#[test]
fn vertical_align_top_and_bottom_pin_to_line_edges() {
    let items = [
        InlineItem::Text {
            text: "BIG".into(),
            style: style(40.0).into(),
            node: None,
        },
        valigned(" up", 10.0, VerticalAlign::Top),
        valigned(" down", 10.0, VerticalAlign::Bottom),
    ];
    let l = layout_inline(&items, Some(500.0), &mut CrudeText);
    let top = l.fragments.iter().find(|f| f.text.contains("up")).unwrap();
    let bot = l
        .fragments
        .iter()
        .find(|f| f.text.contains("down"))
        .unwrap();
    // the tall run governs the line-box height
    assert!(l.size.h >= 40.0);
    // top-aligned run is above the bottom-aligned one, by roughly the box
    assert!(
        bot.rect.y - top.rect.y > 15.0,
        "top {} / bottom {} not separated",
        top.rect.y,
        bot.rect.y
    );
}

#[test]
fn token_widths_match_prefix_sums_across_clusters_and_backtracking() {
    let mut shaped = CrudeText.shape("one  two\nthree long word", &style(13.13));
    for (i, c) in shaped.clusters.iter_mut().enumerate() {
        c.start = (2 * i) as u32;
        c.advance += (i % 3) as f32 * 0.13;
    }
    let mut cursor = Advances::new(&shaped);
    for (a, b) in [
        (0, 3),
        (3, 4),
        (4, 9),
        (9, 9),
        (9, 29),
        (11, 19),
        (19, 44),
        (0, 48),
        (48, 49),
    ] {
        assert_eq!(cursor.width(a, b), shaped.range_width(a, b));
    }
}

#[test]
fn token_slices_preserve_duplicate_clusters_and_visual_order() {
    let mut shaped = FatNewlineGlyphs.shape("abc def", &style(16.));
    shaped.runs[0].glyphs[1].cluster = 0;
    for reverse in [false, true] {
        if reverse {
            shaped.runs[0].glyphs.reverse();
        }
        let paint = PaintShape::new(InlineShape::Owned(shaped.clone()));
        assert_eq!(paint.ordered, !reverse);
        let mut actual = vec![];
        let mut expected = vec![];
        for (start, end) in [(0, 1), (1, 2), (2, 3), (4, 7), (7, 7)] {
            paint.append(&mut actual, start, end);
            expected.extend(shaped.slice_runs(start, end));
            assert_eq!(actual, expected);
        }
    }
}
