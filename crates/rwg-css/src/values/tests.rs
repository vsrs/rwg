use super::*;
use crate::tokenizer::tokenize;

fn vp(src: &str) -> Vec<Token<'_>> {
    tokenize(src)
}

/// The space-separated `hsl()` / `hsv()` with a hue unit, a slash
/// alpha and `turn` / `rad` hues - the hue used to be dropped.
#[test]
fn hue_with_a_unit_and_the_space_syntax() {
    let c = |src: &str| ValueParser::new(&vp(src)).try_color();
    assert_eq!(c("hsl(120deg 100% 50%)"), Some(Color::rgb(0, 255, 0)));
    assert_eq!(c("hsl(120deg, 100%, 50%)"), Some(Color::rgb(0, 255, 0)));
    assert_eq!(c("hsl(120 100% 50%)"), Some(Color::rgb(0, 255, 0)));
    assert_eq!(
        c("hsl(0.5turn 100% 50% / 50%)"),
        Some(Color::rgba(0, 255, 255, 128))
    );
    assert_eq!(
        c("hsla(3.14159rad 100% 50% / 0.5)"),
        Some(Color::rgba(0, 255, 255, 128))
    );
    assert_eq!(c("hsv(240deg 100% 100%)"), Some(Color::rgb(0, 0, 255)));
}

#[test]
fn lengths() {
    let t = vp("12px");
    assert_eq!(
        ValueParser::new(&t).try_length(),
        Some(LengthValue::Dip(12.0))
    );
    let t = vp("12dip");
    assert_eq!(
        ValueParser::new(&t).try_length(),
        Some(LengthValue::Dip(12.0))
    );
    let t = vp("50%");
    assert_eq!(
        ValueParser::new(&t).try_length(),
        Some(LengthValue::Percent(50.0))
    );
    let t = vp("auto");
    assert_eq!(ValueParser::new(&t).try_length(), Some(LengthValue::Auto));
    let t = vp("2em");
    assert_eq!(
        ValueParser::new(&t).try_length(),
        Some(LengthValue::Em(2.0))
    );
}

#[test]
fn colors_hex_named_fn() {
    let t = vp("#ff0000");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(255, 0, 0))
    );
    let t = vp("#f00");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(255, 0, 0))
    );
    let t = vp("rebeccapurple");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(0x66, 0x33, 0x99))
    );
    let t = vp("rgb(1, 2, 3)");
    assert_eq!(ValueParser::new(&t).try_color(), Some(Color::rgb(1, 2, 3)));
    let t = vp("rgba(0,0,0,0.5)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(0, 0, 0, 128))
    );
    let t = vp("hsl(0, 100%, 50%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(255, 0, 0))
    );
}

#[test]
fn length_resolution() {
    let cx = ResolveCtx {
        font_size: 16.0,
        root_font_size: 16.0,
        viewport_w: 1000.0,
        viewport_h: 500.0,
        percent_basis: 200.0,
        container_size: None,
    };
    assert_eq!(LengthValue::Em(2.0).resolve(&cx), Some(32.0));
    assert_eq!(LengthValue::Percent(50.0).resolve(&cx), Some(100.0));
    assert_eq!(LengthValue::Vw(10.0).resolve(&cx), Some(100.0));
    assert_eq!(LengthValue::Auto.resolve(&cx), None);
}

fn cx() -> ResolveCtx {
    ResolveCtx {
        font_size: 10.0,
        root_font_size: 20.0,
        viewport_w: 800.0,
        viewport_h: 600.0,
        percent_basis: 50.0,
        container_size: None,
    }
}

#[test]
fn container_query_length_units_resolve_against_the_container_not_the_viewport() {
    let mut with_container = cx();
    with_container.container_size = Some((300.0, 150.0));
    assert_eq!(LengthValue::Cqw(10.0).resolve(&with_container), Some(30.0));
    assert_eq!(LengthValue::Cqi(10.0).resolve(&with_container), Some(30.0));
    assert_eq!(LengthValue::Cqh(10.0).resolve(&with_container), Some(15.0));
    assert_eq!(LengthValue::Cqb(10.0).resolve(&with_container), Some(15.0));
    assert_eq!(
        LengthValue::Cqmin(10.0).resolve(&with_container),
        Some(15.0)
    );
    assert_eq!(
        LengthValue::Cqmax(10.0).resolve(&with_container),
        Some(30.0)
    );

    // no eligible container ("cx()"'s own default) -- compute to zero,
    // never the viewport (unlike vw/vh, which do fall back).
    let no_container = cx();
    assert_eq!(LengthValue::Cqw(10.0).resolve(&no_container), Some(0.0));
    assert_eq!(LengthValue::Cqmax(10.0).resolve(&no_container), Some(0.0));
}

#[test]
fn try_length_recognizes_every_container_query_unit() {
    // The resolve()-level test above builds `LengthValue::Cq*` directly
    // and so can't catch a typo'd unit string in `try_length`'s match
    // arms (e.g. "cqmix" instead of "cqmax") -- only tokenizing and
    // parsing the real source text can.
    for (src, want) in [
        ("4cqw", LengthValue::Cqw(4.0)),
        ("4cqh", LengthValue::Cqh(4.0)),
        ("4cqi", LengthValue::Cqi(4.0)),
        ("4cqb", LengthValue::Cqb(4.0)),
        ("4cqmin", LengthValue::Cqmin(4.0)),
        ("4cqmax", LengthValue::Cqmax(4.0)),
    ] {
        let t = vp(src);
        assert_eq!(ValueParser::new(&t).try_length(), Some(want), "{src}");
    }
}

#[test]
fn length_resolve_all_units_and_or_zero() {
    let cx = cx();
    assert_eq!(LengthValue::Dip(7.0).resolve(&cx), Some(7.0));
    assert_eq!(LengthValue::Rem(2.0).resolve(&cx), Some(40.0));
    assert_eq!(LengthValue::Vh(50.0).resolve(&cx), Some(300.0));
    assert_eq!(LengthValue::Vmin(10.0).resolve(&cx), Some(60.0));
    assert_eq!(LengthValue::Vmax(10.0).resolve(&cx), Some(80.0));
    assert_eq!(LengthValue::Percent(10.0).resolve(&cx), Some(5.0));
    // percentage with a non-finite basis -> None; resolve_or_zero -> 0
    let mut bad = cx;
    bad.percent_basis = f32::NAN;
    assert_eq!(LengthValue::Percent(10.0).resolve(&bad), None);
    assert_eq!(LengthValue::Percent(10.0).resolve_or_zero(&bad), 0.0);
    assert_eq!(LengthValue::Auto.resolve_or_zero(&cx), 0.0);
    assert_eq!(LengthValue::Dip(3.0).resolve_or_zero(&cx), 3.0);
}

#[test]
fn try_length_number_and_dimension_units() {
    let t = vp("0");
    assert_eq!(
        ValueParser::new(&t).try_length(),
        Some(LengthValue::Dip(0.0))
    );
    for (src, want) in [
        ("10pt", 10.0 * 96.0 / 72.0),
        ("1pc", 16.0),
        ("1in", 96.0),
        ("2.54cm", 96.0),
        ("25.4mm", 96.0),
        ("101.6q", 96.0),
    ] {
        let t = vp(src);
        match ValueParser::new(&t).try_length() {
            Some(LengthValue::Dip(v)) => assert!((v - want).abs() < 1e-2, "{src}: {v}"),
            other => panic!("{src} -> {other:?}"),
        }
    }
    let t = vp("5zz");
    assert_eq!(ValueParser::new(&t).try_length(), None);
    let t = vp("5");
    assert_eq!(ValueParser::new(&t).try_length(), None);
    // a non-length token yields None
    let t = vp("red");
    assert_eq!(ValueParser::new(&t).try_length(), None);
    let t = vp(",");
    assert_eq!(ValueParser::new(&t).try_length(), None);
}

#[test]
fn try_length_does_not_consume_a_token_on_an_unrecognised_unit() {
    // Regression guard: an earlier version advanced the cursor before
    // validating the unit, so a rejected `12pzx` still ate that token --
    // any try_length/try_color/try_ident fallback chain (shorthand
    // parsers use this shape) then resumed from the *next* token instead
    // of retrying at the same one, silently dropping it.
    let t = vp("12pzx 5px");
    let mut p = ValueParser::new(&t);
    assert_eq!(p.try_length(), None, "an unknown unit must fail");
    // the cursor must still be sitting on "12pzx", not past it -- proven
    // two ways: (1) failing identically again (a consumed cursor would
    // instead now sit on "5px" and succeed), and (2) after explicitly
    // stepping past the bad token ourselves, "5px" is read correctly --
    // a consumed cursor would have skipped straight past "5px" too.
    assert_eq!(
        p.try_length(),
        None,
        "must fail identically -- still the same bad token"
    );
    p.next(); // caller's own explicit skip of the token it just rejected
    assert_eq!(
        p.try_length(),
        Some(LengthValue::Dip(5.0)),
        "5px, right after the skipped token"
    );
}

#[test]
fn cursor_api() {
    let t = vp("  a , 3 b");
    let mut p = ValueParser::new(&t);
    p.skip_ws();
    assert_eq!(p.try_ident().as_deref(), Some("a"));
    assert!(p.try_comma());
    assert_eq!(p.try_number(), Some(3.0));
    assert!(!p.try_comma());
    assert_eq!(p.try_ident().as_deref(), Some("b"));
    assert!(p.at_end());
    assert!(p.remaining().is_empty());
    // next() advances and stops at the end
    let mut p2 = ValueParser::new(&t);
    assert!(p2.next().is_some());
    // try_keyword is case-insensitive and only consumes on match
    let t = vp("AUTO");
    let mut p = ValueParser::new(&t);
    assert!(!p.try_keyword("none"));
    assert!(p.try_keyword("auto"));
}

#[test]
fn number_or_percent_and_rest_as_string() {
    let t = vp("40%");
    assert_eq!(ValueParser::new(&t).try_number_or_percent(), Some(0.4));
    let t = vp("2");
    assert_eq!(ValueParser::new(&t).try_number_or_percent(), Some(2.0));
    let t = vp("x");
    assert_eq!(ValueParser::new(&t).try_number_or_percent(), None);
    assert_eq!(ValueParser::new(&t).try_number(), None);
    // whitespace-collapsed + trimmed, case preserved (font-family needs it)
    let t = vp("  Segoe   UI  ");
    assert_eq!(ValueParser::new(&t).rest_as_string(), "Segoe UI");
}

#[test]
fn colors_edge_cases() {
    // currentcolor -> None (caller resolves), cursor not advanced
    let t = vp("currentcolor");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    // #rrggbbaa and #rgba
    let t = vp("#11223344");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(0x11, 0x22, 0x33, 0x44))
    );
    let t = vp("#1234");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(0x11, 0x22, 0x33, 0x44))
    );
    // malformed hex length / digits -> None
    let t = vp("#12345");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    let t = vp("#gg0000");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    // unknown / non-colour function -> None
    let t = vp("calc(1px)");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    // not a colour token at all
    let t = vp("12px");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    // unknown named colour -> None
    let t = vp("notacolour");
    assert_eq!(ValueParser::new(&t).try_color(), None);
}

#[test]
fn color_fn_variants() {
    // rgb with % channels
    let t = vp("rgb(100%, 0%, 50%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(255, 0, 128))
    );
    // rgba alpha as %
    let t = vp("rgba(0,0,0,50%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(0, 0, 0, 128))
    );
    // hsl grey (s=0), and hsla
    let t = vp("hsl(0, 0%, 50%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(128, 128, 128))
    );
    let t = vp("hsla(120, 100%, 25%, 1)");
    let c = ValueParser::new(&t).try_color().unwrap();
    assert!(c.g > c.r && c.g > c.b); // green-ish
    let t = vp("hsva(240, 100%, 100%, 50%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(0, 0, 255, 128))
    );
    // partial saturation: the only case that exposes a wrong chroma/X
    // formula (full saturation makes X = C regardless of the formula
    // used, which is exactly why the case above alone didn't catch it)
    let t = vp("hsv(0, 50%, 100%)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgb(255, 128, 128))
    );
    // too few args -> None
    let t = vp("rgb(1,2)");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    let t = vp("hsl(1,2)");
    assert_eq!(ValueParser::new(&t).try_color(), None);
    // nested function args + slash separator are tolerated
    let t = vp("rgb(1 2 3 / 0.5)");
    assert_eq!(
        ValueParser::new(&t).try_color(),
        Some(Color::rgba(1, 2, 3, 128))
    );
}

#[test]
fn try_color_delegates_an_unrecognized_function_to_the_registry() {
    // ADR-0055: `color-mix()` isn't in try_color's own hand-rolled
    // rgb/hsl/hsv list -- it must reach `functions::CssEvaluator`
    // instead, and the cursor must land exactly on the token *after*
    // the whole call's closing `)`, same as every other try_color path.
    let t = vp("color-mix(in srgb, red, blue) 1px");
    let mut p = ValueParser::new(&t);
    assert_eq!(
        p.try_color(),
        Some(Color::rgb(255, 0, 0).lerp(Color::rgb(0, 0, 255), 0.5))
    );
    assert_eq!(
        p.try_length(),
        Some(LengthValue::Dip(1.0)),
        "cursor landed past the )"
    );
}

#[test]
fn try_color_via_registry_does_not_consume_on_failure() {
    // an unknown function name (not even color-mix), and a color-mix()
    // whose registry evaluation itself fails, must both fail closed,
    // leaving the cursor exactly where it started -- the same try_*
    // contract every other branch in this parser honours.
    for src in ["not-a-colour-fn(1, 2)", "color-mix(in oklch, red, blue)"] {
        let t = vp(src);
        let mut p = ValueParser::new(&t);
        let before = p.remaining().len();
        assert_eq!(p.try_color(), None, "{src}");
        assert_eq!(p.remaining().len(), before, "{src}: cursor must not move");
    }
}

#[test]
fn try_color_via_registry_rejects_var_since_no_custom_properties_are_known_at_parse_time() {
    // Documented v1 gap: typed property values are parsed once, before
    // any element's custom properties exist, so `color-mix()` can't
    // reference `var()` the way it can reference a literal/hex/named
    // colour or a nested rgb()/hsl() call.
    let t = vp("color-mix(in srgb, var(--brand) 40%, white)");
    assert_eq!(ValueParser::new(&t).try_color(), None);
}

#[test]
fn background_color_property_accepts_color_mix() {
    // End-to-end through the real declaration parser, not just
    // `try_color` directly -- proves `color-mix()` is actually usable
    // in author CSS, not only reachable via a unit test that calls
    // `ValueParser` by hand.
    use crate::properties::{Setter, parse_declaration};
    let mut out = Vec::new();
    parse_declaration(
        "background-color",
        "color-mix(in srgb, red 25%, blue 75%)",
        false,
        &mut out,
    );
    assert_eq!(out.len(), 1);
    assert!(matches!(
        out[0].setter,
        Setter::BackgroundColor(c) if c == Color::rgb(255, 0, 0).lerp(Color::rgb(0, 0, 255), 0.75)
    ));
}

#[test]
fn hsv_covers_every_hue_sextant_not_just_the_two_previously_tested() {
    // `hsv_to_rgb`'s `match h as u8 { 0..=4, _ }` has 6 arms; the fixed
    // chroma/X formula (see the comment on `hsv_to_rgb`) needs to be
    // right in all of them, not just the h=0 and h=240 points the
    // existing `color_fn_variants` test happens to touch.
    for (src, want) in [
        ("hsv(0, 100%, 100%)", Color::rgb(255, 0, 0)), // sextant 0: red
        ("hsv(60, 100%, 100%)", Color::rgb(255, 255, 0)), // sextant 1: yellow
        ("hsv(120, 100%, 100%)", Color::rgb(0, 255, 0)), // sextant 2: green
        ("hsv(180, 100%, 100%)", Color::rgb(0, 255, 255)), // sextant 3: cyan
        ("hsv(240, 100%, 100%)", Color::rgb(0, 0, 255)), // sextant 4: blue
        ("hsv(300, 100%, 100%)", Color::rgb(255, 0, 255)), // sextant 5: magenta
    ] {
        let t = vp(src);
        assert_eq!(ValueParser::new(&t).try_color(), Some(want), "{src}");
    }
}
