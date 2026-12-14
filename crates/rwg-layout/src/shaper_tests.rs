use super::*;

#[test]
#[cfg(not(feature = "bidi"))]
fn disabled_bidi_keeps_logical_edit_geometry_without_metadata() {
    let style = ComputedStyle::initial();
    let shaped = CrudeText.shape_dir("a\u{05d0}", &style, true);
    assert!(shaped.visual().is_empty());
    assert!(CrudeText.bidi_levels("a\u{05d0}", None).is_empty());
    assert_eq!(shaped.cluster_at_x(shaped.width), 3);
    assert_eq!(shaped.range_spans(0, 3).as_slice(), &[(0.0, shaped.width)]);
}

fn style(fs: f32) -> ComputedStyle {
    let mut s = ComputedStyle::initial();
    s.font_size = fs;
    s
}

#[test]
fn crude_shape_is_one_cluster_per_char_at_a_fixed_advance() {
    let mut sh = CrudeText;
    let s = sh.shape("ab c", &style(20.0));
    let adv = 20.0 * 0.52;
    assert_eq!(s.clusters.len(), 4);
    assert_eq!(
        s.clusters[0],
        Cluster {
            start: 0,
            advance: adv
        }
    );
    assert_eq!(
        s.clusters[2],
        Cluster {
            start: 2,
            advance: adv
        }
    ); // the space
    assert_eq!(
        s.clusters[3],
        Cluster {
            start: 3,
            advance: adv
        }
    );
    assert!((s.width - 4.0 * adv).abs() < 1e-4);
    assert_eq!(s.text_len, 4);
    // whitespace carries its real advance (no trimming)
    assert!((sh.shape("x  ", &style(20.0)).width - 3.0 * adv).abs() < 1e-4);
}

#[test]
fn crude_shape_counts_multibyte_chars_by_scalar() {
    let mut sh = CrudeText;
    let s = sh.shape("aé中", &style(10.0));
    assert_eq!(s.clusters.len(), 3);
    assert_eq!(s.clusters[1].start, 1); // 'é' after 1-byte 'a'
    assert_eq!(s.clusters[2].start, 3); // '中' after 2-byte 'é'
    assert_eq!(s.text_len, 6);
}

#[test]
fn caret_x_and_cluster_at_x_round_trip() {
    let mut sh = CrudeText;
    let s = sh.shape("hello world", &style(16.0));
    let adv = 16.0 * 0.52;
    assert_eq!(s.caret_x(0), 0.0);
    assert!((s.caret_x(5) - 5.0 * adv).abs() < 1e-4); // before the space
    assert!((s.caret_x(100) - s.width).abs() < 1e-4); // clamps to end
    // a click lands on the nearest boundary
    assert_eq!(s.cluster_at_x(0.0), 0);
    assert_eq!(s.cluster_at_x(-50.0), 0);
    assert_eq!(s.cluster_at_x(s.width + 50.0), 11);
    assert_eq!(s.cluster_at_x(2.6 * adv), 3); // past the middle of char 2
    assert_eq!(s.cluster_at_x(2.4 * adv), 2); // before it
    for b in [0usize, 1, 5, 6, 11] {
        assert_eq!(s.cluster_at_x(s.caret_x(b)), b, "round trip at byte {b}");
    }
}

#[test]
fn range_width_is_the_span_between_two_carets() {
    let mut sh = CrudeText;
    let s = sh.shape("abcdef", &style(10.0));
    let adv = 10.0 * 0.52;
    assert!((s.range_width(1, 4) - 3.0 * adv).abs() < 1e-4);
    assert_eq!(s.range_width(3, 3), 0.0);
    assert_eq!(s.range_width(4, 1), 0.0); // reversed -> 0, not negative
}

#[test]
fn empty_shape_is_well_formed() {
    let mut sh = CrudeText;
    let s = sh.shape("", &style(14.0));
    assert!(s.clusters.is_empty());
    assert_eq!(s.width, 0.0);
    assert_eq!(s.text_len, 0);
    assert_eq!(s.caret_x(0), 0.0);
    assert_eq!(s.cluster_at_x(5.0), 0);
    assert!(s.line_height() > 0.0);
}

#[test]
fn crude_shape_has_no_glyph_runs() {
    // CrudeText leaves `runs` empty - paint falls back to re-shaping.
    assert!(CrudeText.shape("hello", &style(16.0)).runs.is_empty());
}

#[test]
fn slice_runs_filters_glyphs_by_source_byte_range() {
    use rwg_gfx::{FontFace, Glyph, GlyphRun};
    let face = FontFace(std::sync::Arc::new(()));
    let g = |cluster: u32| Glyph {
        id: cluster as u16,
        advance: 10.0,
        dx: 0.0,
        dy: 0.0,
        cluster,
    };
    let s = Shaped {
        runs: vec![
            GlyphRun {
                face: face.clone(),
                em: 16.0,
                // one glyph per source byte 0..6, plus a fallback-font run for byte 6..8
                glyphs: (0..6).map(g).collect(),
            },
            GlyphRun {
                face: FontFace(std::sync::Arc::new(())),
                em: 16.0,
                glyphs: vec![g(6), g(7)],
            },
        ],
        text_len: 8,
        ..Default::default()
    };

    // half-open: [2, 6) keeps clusters 2..=5 from the first run, none of the second
    let mid = s.slice_runs(2, 6);
    assert_eq!(mid.len(), 1);
    assert_eq!(
        mid[0].glyphs.iter().map(|x| x.cluster).collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );

    // a range spanning both runs keeps both, each trimmed
    let both = s.slice_runs(4, 7);
    assert_eq!(both.len(), 2);
    assert_eq!(
        both[0].glyphs.iter().map(|x| x.cluster).collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(
        both[1].glyphs.iter().map(|x| x.cluster).collect::<Vec<_>>(),
        [6]
    );

    // an empty range drops every run
    assert!(s.slice_runs(3, 3).is_empty());
}

/// ADR-0202 stage 3: a right-to-left run's caret slots run from its right
/// edge leftwards; a click finds the slot nearest it; a range crossing a
/// change of direction is several spans.
#[cfg(feature = "bidi")]
#[test]
fn caret_geometry_in_bidi_text() {
    let s = ComputedStyle::initial();
    let adv = 16.0 * 0.52;
    // three Hebrew letters (two bytes each), read right to left
    let he = "\u{05D0}\u{05D1}\u{05D2}";
    let sh = CrudeText.shape_dir(he, &s, true);
    assert_eq!(sh.visual().len(), 3);
    assert!(
        (sh.caret_x(0) - 3.0 * adv).abs() < 0.01,
        "the start is the right edge"
    );
    assert!((sh.caret_x(2) - 2.0 * adv).abs() < 0.01);
    assert!(sh.caret_x(6).abs() < 0.01, "the end is the left edge");
    assert_eq!(sh.cluster_at_x(0.1), 6);
    assert_eq!(sh.cluster_at_x(3.0 * adv - 0.1), 0);
    assert_eq!(sh.cluster_at_x(2.0 * adv + 0.2), 2);

    // "ab " then Hebrew, left to right: the Hebrew is reversed after the space
    let mixed = "ab \u{05D0}\u{05D1}";
    let m = CrudeText.shape_dir(mixed, &s, false);
    assert!(
        (m.caret_x(3) - 5.0 * adv).abs() < 0.01,
        "the Hebrew starts at its right"
    );
    // "b" and "א": two spans, the Hebrew's at the far right
    let spans = m.range_spans(1, 5);
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert!((spans[0].0 - adv).abs() < 0.01 && (spans[1].1 - 5.0 * adv).abs() < 0.01);

    // left-to-right text keeps no visual table
    assert!(CrudeText.shape_dir("plain", &s, false).visual.is_none());
}
