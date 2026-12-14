//! The CoreText engine against the real fonts of the machine.

use super::*;

fn style(size: f32) -> ComputedStyle {
    let mut s = ComputedStyle::initial();
    s.font_family = "system-ui".into();
    s.font_size = size;
    s
}

#[test]
fn metrics_are_the_fonts() {
    let mut t = CoreTextText::new();
    let m = t.font_metrics(&style(20.0));
    // the system font: an ascent near an em, capitals taller than the x
    assert!(m.ascent > 15.0 && m.ascent < 25.0, "{m:?}");
    assert!(m.descent > 2.0 && m.descent < 10.0, "{m:?}");
    assert!(m.cap_height > m.x_height && m.x_height > 5.0, "{m:?}");
    assert_eq!(m.line_gap, 0.0);
}

#[test]
fn shaping_gives_a_cluster_per_grapheme_and_glyphs_as_wide() {
    let mut t = CoreTextText::new();
    let s = t.shape("Hello", &style(16.0));
    assert_eq!(s.clusters.len(), 5);
    assert_eq!(s.text_len, 5);
    assert!(s.width > 20.0 && s.width < 60.0, "{}", s.width);
    let glyphs: f32 = s.runs.iter().map(|r| r.width()).sum();
    assert!((glyphs - s.width).abs() < 0.01, "{glyphs} vs {}", s.width);
    // the face is a CTFont the renderer can draw
    assert!(
        s.runs[0]
            .face
            .0
            .downcast_ref::<CFRetained<CTFont>>()
            .is_some()
    );
    // byte offsets, in order
    let starts: Vec<u32> = s.clusters.iter().map(|c| c.start).collect();
    assert_eq!(starts, [0, 1, 2, 3, 4]);
}

#[test]
fn a_combining_mark_is_in_its_base_letters_cluster() {
    let mut t = CoreTextText::new();
    // "e" + COMBINING ACUTE, then "x"
    let s = t.shape("e\u{301}x", &style(16.0));
    assert_eq!(s.clusters.len(), 2);
    assert_eq!(s.clusters[1].start, 3);
    assert!(s.clusters[0].advance > 0.0);
}

#[test]
fn an_emoji_falls_back_to_a_colour_font() {
    let mut t = CoreTextText::new();
    let s = t.shape("a\u{1F600}", &style(16.0));
    assert_eq!(s.clusters.len(), 2);
    assert!(s.runs.len() >= 2, "a run for the emoji's own font");
    let names: Vec<String> = s
        .runs
        .iter()
        .map(|r| {
            let f = r.face.0.downcast_ref::<CFRetained<CTFont>>().unwrap();
            // SAFETY: a live font
            unsafe { f.family_name() }.to_string()
        })
        .collect();
    assert!(names.iter().any(|n| n.contains("Emoji")), "{names:?}");
}

#[test]
fn letter_spacing_widens_the_run() {
    let mut t = CoreTextText::new();
    let plain = t.shape("abcd", &style(16.0)).width;
    let mut st = style(16.0);
    st.inh_mut().letter_spacing = 2.0;
    let spaced = t.shape("abcd", &st).width;
    assert!((spaced - plain - 8.0).abs() < 0.5, "{plain} -> {spaced}");
}

#[test]
fn measuring_wraps_at_the_width_given() {
    let mut t = CoreTextText::new();
    let st = style(16.0);
    let one = t.measure("alpha beta gamma delta", &st, None);
    assert_eq!(one.h, st.line_height_px());
    let wrapped = t.measure("alpha beta gamma delta", &st, Some(one.w * 0.6));
    assert!(wrapped.h >= 2.0 * st.line_height_px(), "{wrapped:?}");
    assert!(wrapped.w <= one.w * 0.6 + 0.5);
    // min-content: the widest word
    let min = t.measure("alpha beta gamma delta", &st, Some(0.0));
    assert!(min.w < one.w / 2.0 && min.w > 0.0);
    // a line's width leaves its trailing space out, the run's own doesn't
    let spaced = t.measure("alpha ", &st, None).w;
    assert!((spaced - t.measure("alpha", &st, None).w).abs() < 0.01);
    assert!(t.measure("   ", &st, None).w > 5.0);
}

#[test]
fn measuring_and_shaping_agree() {
    let mut t = CoreTextText::new();
    let st = style(15.0);
    let w = t.measure("display list -> D2D", &st, None).w;
    let s = t.shape("display list -> D2D", &st).width;
    assert!((w - s).abs() < 0.5, "{w} vs {s}");
}

#[cfg(feature = "bidi")]
#[test]
fn right_to_left_text_has_a_visual_map_and_runs_left_to_right() {
    let mut t = CoreTextText::new();
    // Hebrew "shalom"
    let s = t.shape_dir("\u{5E9}\u{5DC}\u{5D5}\u{5DD}", &style(16.0), true);
    assert_eq!(s.clusters.len(), 4);
    let v = s.visual();
    assert_eq!(v.len(), 4);
    assert!(v.iter().all(|c| c.rtl));
    // the first letter is drawn rightmost
    assert!(v[0].left > v[3].left);
    // glyphs come left to right: offsets small, as the pen moves with them
    for r in &s.runs {
        for g in &r.glyphs {
            assert!(g.dx.abs() < 1.0, "{g:?}");
        }
    }
}

#[test]
fn a_family_list_falls_through_to_an_installed_one() {
    let f = font_for("NoSuchFamilyAnywhere, Helvetica", 12.0, 400, false);
    // SAFETY: a live font
    assert_eq!(unsafe { f.family_name() }.to_string(), "Helvetica");
    let bold = font_for("NoSuchFamilyAnywhere", 12.0, 700, false);
    // SAFETY: a live font
    assert!(unsafe { bold.symbolic_traits() }.contains(CTFontSymbolicTraits::TraitBold));
}

/// Timing (ADR-0242, ADR-0250): `cargo test -p rwg-text --release --lib --
/// --ignored coretext_shape_timing --nocapture`. Shapes UI labels and a
/// long line, the font cache warm - with CoreText, and from the cache of
/// shaped runs - and prints the time per run.
#[test]
#[ignore]
fn coretext_shape_timing() {
    let mut t = CoreTextText::new();
    let st = style(14.0);
    for (what, text) in [
        ("label", "Save changes"),
        (
            "sentence",
            "A Sciter-like HTML/CSS engine, rendered with CoreText.",
        ),
        ("long line", &"lorem ipsum dolor sit amet ".repeat(8)),
    ] {
        t.shape(text, &st);
        let n = 2000;
        let start = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(t.shape_uncached(text, &st, false, false));
        }
        let shaped = start.elapsed() / n;
        let start = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(t.shape(text, &st));
        }
        let cached = start.elapsed() / n;
        println!(
            "shape {what:>9} ({} bytes): {shaped:?}, cached {cached:?}",
            text.len()
        );
    }
}

#[test]
fn a_run_shaped_again_comes_from_the_cache_and_matches() {
    let mut t = CoreTextText::new();
    let st = style(16.0);
    let a = t.shape("cached text", &st);
    let b = t.shape("cached text", &st);
    assert_eq!(a, b);
    assert_eq!(t.shaped.len(), 1);
    // another style is another entry
    let mut big = st.clone();
    big.font_size = 20.0;
    assert!(t.shape("cached text", &big).width > a.width);
    assert_eq!(t.shaped.len(), 2);
}

/// ADR-0260: CSS's choice among a family's weights - for 400 to 500 up
/// to 500 first, below 400 lighter first, above 500 heavier first.
#[test]
fn a_weight_picks_as_css_does() {
    let pick = |have: &[f64], want: f64| pick_weight(have.iter().copied(), want).map(|i| have[i]);
    let regular_bold = [400.0, 700.0];
    assert_eq!(pick(&regular_bold, 500.0), Some(400.0));
    assert_eq!(pick(&regular_bold, 600.0), Some(700.0));
    assert_eq!(
        pick(&regular_bold, 300.0),
        Some(400.0),
        "nothing lighter: heavier"
    );
    let many = [100.0, 300.0, 400.0, 500.0, 700.0, 900.0];
    assert_eq!(pick(&many, 450.0), Some(500.0));
    assert_eq!(pick(&many, 200.0), Some(100.0));
    assert_eq!(pick(&many, 800.0), Some(900.0));
    assert_eq!(
        pick(&[300.0, 900.0], 400.0),
        Some(300.0),
        "up to 500, then lighter"
    );
    assert_eq!(pick(&[], 400.0), None);
    assert!((trait_of(500) - 0.23).abs() < 1e-9 && (css_of(0.3) - 600.0).abs() < 1e-9);
    assert!((trait_of(650) - 0.35).abs() < 1e-9);
}

/// Every weight of the system font, a family's nearest face of normal
/// width, the italic of a weight.
#[test]
fn a_font_has_the_weight_css_asks_for() {
    // SAFETY: a live font
    let name =
        |f: &str, w: u16, i: bool| unsafe { font_for(f, 16.0, w, i).full_name() }.to_string();
    for (w, face) in [
        (100, "Ultralight"),
        (300, "Light"),
        (500, "Medium"),
        (600, "Semibold"),
        (700, "Bold"),
        (900, "Black"),
    ] {
        assert!(
            name("system-ui", w, false).ends_with(face),
            "{w}: {}",
            name("system-ui", w, false)
        );
    }
    assert_eq!(name("Menlo", 500, false), "Menlo Regular");
    assert_eq!(name("Menlo", 600, false), "Menlo Bold");
    assert_eq!(name("Helvetica Neue", 500, false), "Helvetica Neue Medium");
    assert_eq!(name("Helvetica Neue", 300, false), "Helvetica Neue Light");
    // its heaviest of normal width, not the condensed black
    assert_eq!(name("Helvetica Neue", 900, false), "Helvetica Neue Bold");
    assert_eq!(
        name("Helvetica Neue", 700, true),
        "Helvetica Neue Bold Italic"
    );
    assert_eq!(name("Avenir Next", 600, false), "Avenir Next Demi Bold");
    assert!(
        name("system-ui", 600, true).contains("Semibold Italic"),
        "{}",
        name("system-ui", 600, true)
    );
}

/// ADR-0261: UAX #9's levels - DirectWrite's test's cases, and the number
/// rules the approximation missed: a separator inside a number, a sign
/// or currency before it, Arabic digits.
#[cfg(feature = "bidi")]
#[test]
fn bidi_levels_are_uax9s() {
    use rwg_layout::TextShaper;
    let mut t = CoreTextText::new();
    let per_char = |t: &mut CoreTextText, s: &str, rtl| {
        let lv = t.bidi_levels(s, rtl);
        s.char_indices().map(|(b, _)| lv[b]).collect::<Vec<u8>>()
    };
    let text = "ab \u{05D0}\u{05D1} 12";
    assert_eq!(
        per_char(&mut t, text, Some(false)),
        [0, 0, 0, 1, 1, 1, 2, 2]
    );
    let rtl = per_char(&mut t, "\u{05D0}\u{05D1} 12.", Some(true));
    assert_eq!((rtl[0], *rtl.last().unwrap()), (1, 1));
    // "1,000.50" in Hebrew: one number, read left to right (W4)
    assert_eq!(
        per_char(&mut t, "\u{05D0} 1,000.50", Some(true)),
        [1, 1, 2, 2, 2, 2, 2, 2, 2, 2]
    );
    // "$5": the currency sign joins the number (W5); the minus before it
    // is a neutral between right-to-left and a number (W6, N1)
    assert_eq!(
        per_char(&mut t, "\u{05D0} -$5", Some(true)),
        [1, 1, 1, 2, 2]
    );
    // Arabic digits after an Arabic letter: an Arabic number
    assert_eq!(
        per_char(&mut t, "\u{0627} \u{0661}\u{0662}", None),
        [1, 1, 2, 2]
    );
}
