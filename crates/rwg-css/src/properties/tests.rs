use super::*;

#[test]
#[cfg(not(feature = "grid"))]
fn disabled_grid_has_no_longhands_but_flex_gap_still_parses() {
    for (name, value) in [
        ("grid-template-columns", "1fr"),
        ("grid-row", "span 2"),
        ("grid-auto-flow", "row"),
    ] {
        // Unknown CSS remains observable through the generic raw-property
        // API; it must not allocate or populate typed grid longhands.
        assert!(matches!(parse(name, value).as_slice(), [Setter::Raw(n, _)] if n == name));
    }
    assert!(!parse("gap", "10px").is_empty());
}

fn parse(name: &str, val: &str) -> Vec<Setter> {
    let mut out = Vec::new();
    parse_declaration(name, val, false, &mut out);
    out.into_iter().map(|d| d.setter).collect()
}

#[test]
fn margin_shorthand_expands() {
    let s = parse("margin", "10px 20px");
    assert_eq!(s.len(), 4);
    assert!(matches!(
        s[0],
        Setter::Margin(Side::Top, LengthValue::Dip(10.0))
    ));
    assert!(matches!(
        s[1],
        Setter::Margin(Side::Right, LengthValue::Dip(20.0))
    ));
    assert!(matches!(
        s[3],
        Setter::Margin(Side::Left, LengthValue::Dip(20.0))
    ));
}

#[test]
fn border_shorthand() {
    let s = parse("border", "2px solid red");
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::BorderWidth(Side::Top, w) if *w == 2.0))
    );
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::BorderStyleSide(_, BorderStyle::Solid)))
    );
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::BorderColorSide(_, c) if *c == Color::rgb(255,0,0)))
    );
    assert_eq!(s.len(), 12);
}

#[test]
fn display_variants() {
    assert!(matches!(
        parse("display", "flex")[0],
        Setter::Display(Display::Flex)
    ));
    for (v, d) in [
        ("inline flex", Display::InlineFlex),
        ("inline-flex", Display::InlineFlex),
        ("inline grid", Display::InlineGrid),
        ("inline-grid", Display::InlineGrid),
        ("inline-block", Display::InlineBlock),
    ] {
        assert!(
            matches!(parse("display", v)[0], Setter::Display(x) if x == d),
            "{v}"
        );
    }
    assert!(matches!(
        parse("display", "none")[0],
        Setter::Display(Display::None)
    ));
}

#[test]
fn table_displays_are_feature_gated() {
    let names = [
        "table",
        "inline-table",
        "table-row-group",
        "table-header-group",
        "table-footer-group",
        "table-row",
        "table-cell",
        "table-column",
        "table-column-group",
        "table-caption",
    ];
    for name in names {
        assert_eq!(
            !parse("display", name).is_empty(),
            cfg!(feature = "table"),
            "{name}"
        );
    }
    #[cfg(feature = "table")]
    assert!(matches!(
        parse("display", "inline table")[0],
        Setter::Display(Display::InlineTable)
    ));
}

#[test]
fn flex_shorthand() {
    let s = parse("flex", "1 1 auto");
    assert!(matches!(s[0], Setter::FlexGrow(g) if g == 1.0));
    assert!(matches!(s[2], Setter::FlexBasis(LengthValue::Auto)));
}

#[test]
fn gap_shorthand() {
    let s = parse("gap", "8px 16px");
    assert!(matches!(s[0], Setter::RowGap(LengthValue::Dip(8.0))));
    assert!(matches!(s[1], Setter::ColumnGap(LengthValue::Dip(16.0))));
}

#[test]
fn behavior_list_and_none() {
    let s = parse("behavior", "check");
    assert!(matches!(&s[0], Setter::Behavior(v) if v.len() == 1 && v[0] == "check"));
    let s = parse("behavior", "button popup-menu");
    assert!(matches!(&s[0], Setter::Behavior(v) if v.len() == 2 && v[1] == "popup-menu"));
    let s = parse("behavior", "none");
    assert!(matches!(&s[0], Setter::Behavior(v) if v.is_empty()));
}

#[test]
fn vertical_align_keywords_and_lengths() {
    assert!(matches!(
        parse("vertical-align", "super")[0],
        Setter::VerticalAlign(VerticalAlign::Super)
    ));
    assert!(matches!(
        parse("vertical-align", "text-bottom")[0],
        Setter::VerticalAlign(VerticalAlign::TextBottom)
    ));
    assert!(matches!(
        parse("vertical-align", "middle")[0],
        Setter::VerticalAlign(VerticalAlign::Middle)
    ));
    assert!(matches!(
        parse("vertical-align", "cap-middle")[0],
        Setter::VerticalAlign(VerticalAlign::CapMiddle)
    ));
    assert!(matches!(
        parse("vertical-align", "4px")[0],
        Setter::VerticalAlign(VerticalAlign::Length(v)) if (v - 4.0).abs() < 0.01
    ));
    assert!(matches!(
        parse("vertical-align", "-25%")[0],
        Setter::VerticalAlign(VerticalAlign::Percent(v)) if (v + 25.0).abs() < 0.01
    ));
    // unknown keyword: nothing emitted (not stashed raw)
    assert!(parse("vertical-align", "bogus").is_empty());
}

#[test]
fn unknown_prop_is_raw() {
    let s = parse("mask", "url(x)");
    assert!(matches!(&s[0], Setter::Raw(k, _) if k == "mask"));
}

#[test]
fn custom_prop() {
    let s = parse("--brand", "#08f");
    assert!(matches!(&s[0], Setter::Custom(k, v) if k == "--brand" && v == "#08f"));
}

#[test]
fn scrollbar_width_keywords_and_length() {
    assert!(matches!(
        parse("scrollbar-width", "auto")[0],
        Setter::ScrollbarWidth(LengthValue::Dip(6.0))
    ));
    assert!(matches!(
        parse("scrollbar-width", "thin")[0],
        Setter::ScrollbarWidth(LengthValue::Dip(4.0))
    ));
    assert!(matches!(
        parse("scrollbar-width", "none")[0],
        Setter::ScrollbarWidth(LengthValue::Dip(0.0))
    ));
    assert!(matches!(
        parse("scrollbar-width", "9px")[0],
        Setter::ScrollbarWidth(LengthValue::Dip(9.0))
    ));
}

#[test]
fn scrollbar_color_thumb_and_track() {
    let s = parse("scrollbar-color", "#c1c1c1 #eee");
    assert!(matches!(s[0], Setter::ScrollbarColor(t, tr)
        if t == Color::rgb(0xc1, 0xc1, 0xc1) && tr == Color::rgb(0xee, 0xee, 0xee)));
    // single value -> transparent track
    let s = parse("scrollbar-color", "red");
    assert!(matches!(s[0], Setter::ScrollbarColor(t, tr)
        if t == Color::rgb(255, 0, 0) && tr == Color::TRANSPARENT));
    // `auto` keeps the initial value (no setter)
    assert!(parse("scrollbar-color", "auto").is_empty());
}

#[test]
fn scrollbar_margin_logical_triple() {
    // ends inner outer
    let s = parse("scrollbar-margin", "4px 0 2px");
    assert!(matches!(
        s[0],
        Setter::ScrollbarMarginEnds(Some(LengthValue::Dip(4.0)))
    ));
    assert!(matches!(
        s[1],
        Setter::ScrollbarMarginInner(LengthValue::Dip(0.0))
    ));
    assert!(matches!(
        s[2],
        Setter::ScrollbarMarginOuter(LengthValue::Dip(2.0))
    ));
    // `auto` ends -> match border-radius
    let s = parse("scrollbar-margin", "auto 3px");
    assert!(matches!(s[0], Setter::ScrollbarMarginEnds(None)));
    assert!(matches!(
        s[1],
        Setter::ScrollbarMarginInner(LengthValue::Dip(3.0))
    ));
    assert_eq!(s.len(), 2);
}

#[test]
fn list_style_sets_type_and_position() {
    use ListStylePosition as P;
    use ListStyleType as T;
    let both = |v: &str| match parse("list-style", v).as_slice() {
        [Setter::ListStyleType(t), Setter::ListStylePosition(p)] => Some((*t, *p)),
        _ => None,
    };
    assert_eq!(both("inside square"), Some((T::Square, P::Inside)));
    // the part left out is its initial value
    assert_eq!(both("inside"), Some((T::Disc, P::Inside)));
    assert_eq!(both("none"), Some((T::None, P::Outside)));
    assert_eq!(both("inside wobbly"), None, "a word it doesn't know");
    assert!(matches!(
        parse("list-style-position", "inside").as_slice(),
        [Setter::ListStylePosition(P::Inside)]
    ));
    assert!(parse("list-style-position", "middle").is_empty());
}

#[test]
fn scrollbar_thumb_margin_one_or_two() {
    let s = parse("scrollbar-thumb-margin", "2px");
    assert!(matches!(
        s[0],
        Setter::ScrollbarThumbMargin(LengthValue::Dip(2.0), LengthValue::Dip(2.0))
    ));
    let s = parse("scrollbar-thumb-margin", "1px 3px");
    assert!(matches!(
        s[0],
        Setter::ScrollbarThumbMargin(LengthValue::Dip(1.0), LengthValue::Dip(3.0))
    ));
}

fn has(name: &str, val: &str, pred: impl Fn(&Setter) -> bool) {
    let s = parse(name, val);
    assert!(s.iter().any(&pred), "{name}: {val} -> {s:?}");
}

#[test]
fn word_breaking_properties() {
    has("overflow-wrap", "anywhere", |s| {
        matches!(s, Setter::OverflowWrap(OverflowWrap::Anywhere))
    });
    has("word-wrap", "break-word", |s| {
        matches!(s, Setter::OverflowWrap(OverflowWrap::BreakWord))
    });
    has("word-break", "break-all", |s| {
        matches!(s, Setter::WordBreak(WordBreak::BreakAll))
    });
    has("word-break", "break-word", |s| {
        matches!(s, Setter::WordBreak(WordBreak::BreakWord))
    });
    assert!(parse("overflow-wrap", "break-all").is_empty());
    has(
        "tab-size",
        "4",
        |s| matches!(s, Setter::TabSpaces(n) if *n == 4.0),
    );
    has("tab-size", "20px", |s| matches!(s, Setter::TabLength(_)));
    assert!(parse("tab-size", "-2").is_empty());
    has("tab-key", "insert", |s| {
        matches!(s, Setter::TabKey(TabKey::Insert))
    });
    has("tab-key", "focus", |s| {
        matches!(s, Setter::TabKey(TabKey::Focus))
    });
    has("tab-key", "spaces", |s| {
        matches!(s, Setter::TabKey(TabKey::Spaces))
    });
    assert!(parse("tab-key", "tabs").is_empty());
}

#[test]
fn caret_properties() {
    let red = rwg_value::Color::rgb(255, 0, 0);
    has(
        "caret-color",
        "red",
        |s| matches!(s, Setter::CaretColor(Some(c)) if *c == red),
    );
    has("caret-color", "auto", |s| {
        matches!(s, Setter::CaretColor(None))
    });
    has("caret-color", "currentColor", |s| {
        matches!(s, Setter::CaretColor(None))
    });
    for (v, k) in [
        ("auto", CaretShape::Auto),
        ("bar", CaretShape::Bar),
        ("block", CaretShape::Block),
        ("underscore", CaretShape::Underscore),
    ] {
        has(
            "caret-shape",
            v,
            |s| matches!(s, Setter::CaretShape(x) if *x == k),
        );
    }
    assert!(parse("caret-shape", "round").is_empty());
    has("caret-animation", "manual", |s| {
        matches!(s, Setter::CaretAnimation(CaretAnimation::Manual))
    });
    has("caret-animation", "auto", |s| {
        matches!(s, Setter::CaretAnimation(CaretAnimation::Auto))
    });
    has("caret-blink-time", "auto", |s| {
        matches!(s, Setter::CaretBlinkTime(None))
    });
    has(
        "caret-blink-time",
        "0.4s",
        |s| matches!(s, Setter::CaretBlinkTime(Some(t)) if (*t - 400.0).abs() < 0.01),
    );
    has(
        "caret-blink-time",
        "250ms",
        |s| matches!(s, Setter::CaretBlinkTime(Some(t)) if (*t - 250.0).abs() < 0.01),
    );
    assert!(parse("caret-blink-time", "-1s").is_empty());
    has("caret-foreground", "auto", |s| {
        matches!(s, Setter::CaretForeground(None))
    });
    has(
        "caret-foreground",
        "#000",
        |s| matches!(s, Setter::CaretForeground(Some(c)) if *c == rwg_value::Color::rgb(0, 0, 0)),
    );
    // the text's own colour would vanish on a block of it
    assert!(parse("caret-foreground", "currentcolor").is_empty());
    assert!(parse("caret-blink-time", "1s, 2s").is_empty());
}

#[test]
fn box_and_position_properties() {
    has("position", "absolute", |s| {
        matches!(s, Setter::Position(Position::Absolute))
    });
    has("position", "sticky", |s| {
        matches!(s, Setter::Position(Position::Sticky))
    });
    has("box-sizing", "border-box", |s| {
        matches!(s, Setter::BoxSizing(BoxSizing::BorderBox))
    });
    has("box-sizing", "content-box", |s| {
        matches!(s, Setter::BoxSizing(BoxSizing::ContentBox))
    });
    has("width", "50%", |s| {
        matches!(s, Setter::Width(LengthValue::Percent(50.0)))
    });
    has("min-width", "0", |s| matches!(s, Setter::MinWidth(_)));
    has("max-width", "300px", |s| matches!(s, Setter::MaxWidth(_)));
    // `none`: no limit, the initial value
    has("max-width", "none", |s| {
        matches!(s, Setter::MaxWidth(LengthValue::Auto))
    });
    has("max-height", "none", |s| {
        matches!(s, Setter::MaxHeight(LengthValue::Auto))
    });
}

/// rwg's own `size` shorthand (ADR-0217): `width` and `height`, one value
/// for both.
#[test]
fn size_sets_width_and_height() {
    use LengthValue::*;
    let wh = |val: &str| -> Option<(LengthValue, LengthValue)> {
        let s = parse("size", val);
        match s.as_slice() {
            [Setter::Width(w), Setter::Height(h)] => Some((*w, *h)),
            _ => None,
        }
    };
    assert_eq!(wh("fit-content"), Some((FitContent, FitContent)));
    assert_eq!(wh("480px fit-content"), Some((Dip(480.0), FitContent)));
    assert_eq!(wh("max-content 50%"), Some((MaxContent, Percent(50.0))));
    assert_eq!(wh("auto 120px"), Some((Auto, Dip(120.0))));
    // calc() and friends, as width / height take them
    assert!(wh("calc(100% - 20px) 40px").is_some());
    // three values, or something that isn't a size: nothing
    assert_eq!(wh("1px 2px 3px"), None);
    assert_eq!(wh("red"), None);
    assert_eq!(crate::global::longhands("size"), ["width", "height"]);
    // a host function answering a pair of sizes is both axes; tested
    // where a document's registry is (rwg-engine)
}

#[test]
fn container_type_and_name_and_shorthand() {
    // ADR-0054
    has("container-type", "normal", |s| {
        matches!(s, Setter::ContainerType(ContainerType::Normal))
    });
    has("container-type", "inline-size", |s| {
        matches!(s, Setter::ContainerType(ContainerType::InlineSize))
    });
    has("container-type", "size", |s| {
        matches!(s, Setter::ContainerType(ContainerType::Size))
    });
    // an unknown keyword is dropped, not silently coerced
    assert!(parse("container-type", "block-size").is_empty());

    has(
        "container-name",
        "sidebar",
        |s| matches!(s, Setter::ContainerName(Some(n)) if n == "sidebar"),
    );
    has("container-name", "none", |s| {
        matches!(s, Setter::ContainerName(None))
    });

    // shorthand: `<name>? / <type>`
    let s = parse("container", "sidebar / inline-size");
    assert!(
        s.iter()
            .any(|s| matches!(s, Setter::ContainerType(ContainerType::InlineSize)))
    );
    assert!(
        s.iter()
            .any(|s| matches!(s, Setter::ContainerName(Some(n)) if n == "sidebar"))
    );
    // shorthand with no name
    let s = parse("container", "size");
    assert!(
        s.iter()
            .any(|s| matches!(s, Setter::ContainerType(ContainerType::Size)))
    );
    assert!(s.iter().any(|s| matches!(s, Setter::ContainerName(None))));
    has("height", "10px", |s| {
        matches!(s, Setter::Height(LengthValue::Dip(10.0)))
    });
    has("min-height", "1em", |s| matches!(s, Setter::MinHeight(_)));
    has("max-height", "5rem", |s| matches!(s, Setter::MaxHeight(_)));
}

#[test]
fn app_region_parses_every_value_and_defaults_to_none() {
    // ADR-0058
    has("app-region", "drag", |s| {
        matches!(s, Setter::AppRegion(AppRegion::Drag))
    });
    has("app-region", "minimize", |s| {
        matches!(s, Setter::AppRegion(AppRegion::Minimize))
    });
    has("app-region", "maximize", |s| {
        matches!(s, Setter::AppRegion(AppRegion::Maximize))
    });
    has("app-region", "close", |s| {
        matches!(s, Setter::AppRegion(AppRegion::Close))
    });
    has("app-region", "none", |s| {
        matches!(s, Setter::AppRegion(AppRegion::None))
    });
    // an unrecognized keyword is dropped, not silently coerced to `none`
    assert!(parse("app-region", "drag-region").is_empty());
    // the initial value, with no declaration at all
    assert_eq!(ComputedStyle::initial().rare().app_region, AppRegion::None);
    for (p, side) in [
        ("top", Side::Top),
        ("right", Side::Right),
        ("bottom", Side::Bottom),
        ("left", Side::Left),
    ] {
        has(
            p,
            "3px",
            move |s| matches!(s, Setter::Inset(x, _) if *x == side),
        );
    }
    assert_eq!(parse("inset", "1px 2px 3px 4px").len(), 4);
}

#[test]
fn material_is_a_list_of_names_and_a_paint_change() {
    // ADR-0271: the host knows the names, not this parser
    has(
        "material",
        "Mica-Alt  sidebar",
        |s| matches!(s, Setter::Material(Some(v)) if &**v == "mica-alt sidebar"),
    );
    has("material", "none", |s| matches!(s, Setter::Material(None)));
    assert!(ComputedStyle::initial().rare().material.is_none());

    let a = ComputedStyle::initial();
    let mut b = a.clone();
    b.rare_mut().material = Some("sidebar".into());
    assert_eq!(a.diff_kind(&b), Some(ChangeKind::Paint));
}

#[test]
fn margin_padding_sides() {
    for (p, mk) in [
        ("margin-top", "top"),
        ("margin-right", "right"),
        ("margin-bottom", "bottom"),
        ("margin-left", "left"),
        ("padding-top", "top"),
        ("padding-right", "right"),
        ("padding-bottom", "bottom"),
        ("padding-left", "left"),
    ] {
        let _ = mk;
        has(p, "7px", |s| {
            matches!(s, Setter::Margin(_, LengthValue::Dip(7.0)))
                || matches!(s, Setter::Padding(_, LengthValue::Dip(7.0)))
        });
    }
    assert_eq!(parse("padding", "1px 2px 3px").len(), 4);
}

#[test]
fn border_longhands() {
    has(
        "border-top",
        "2px solid red",
        |s| matches!(s, Setter::BorderWidth(Side::Top, w) if *w == 2.0),
    );
    has(
        "border-width",
        "1px 2px 3px 4px",
        |s| matches!(s, Setter::BorderWidth(Side::Left, w) if *w == 4.0),
    );
    has("border-style", "dashed", |s| {
        matches!(s, Setter::BorderStyleSide(_, BorderStyle::Dashed))
    });
    has("border-color", "#0f0", |s| {
        matches!(s, Setter::BorderColorSide(_, _))
    });
    has(
        "border-top-width",
        "4px",
        |s| matches!(s, Setter::BorderWidth(Side::Top, w) if *w == 4.0),
    );
    has("border-left-style", "dotted", |s| {
        matches!(s, Setter::BorderStyleSide(Side::Left, BorderStyle::Dotted))
    });
    has("border-bottom-color", "blue", |s| {
        matches!(s, Setter::BorderColorSide(Side::Bottom, _))
    });
    has(
        "border-radius",
        "4px",
        |s| matches!(s, Setter::BorderRadius(r) if r[0] == LengthValue::Dip(4.0)),
    );
    has(
        "border-radius",
        "1px 2px 3px 4px",
        |s| matches!(s, Setter::BorderRadius(r) if r[3] == LengthValue::Dip(4.0)),
    );
    // `thin`/`medium`/`thick` keyword widths in the shorthand
    has(
        "border",
        "thick dotted",
        |s| matches!(s, Setter::BorderWidth(_, w) if *w == 5.0),
    );
}

#[test]
fn outline_longhands_and_shorthand() {
    // ADR-0056
    has(
        "outline-width",
        "3px",
        |s| matches!(s, Setter::OutlineWidth(w) if *w == 3.0),
    );
    has("outline-style", "dashed", |s| {
        matches!(s, Setter::OutlineStyle(BorderStyle::Dashed))
    });
    // `auto` (the spec's "platform picks a style" value) folds to Solid
    // -- this engine has no platform ring to defer to.
    has("outline-style", "auto", |s| {
        matches!(s, Setter::OutlineStyle(BorderStyle::Solid))
    });
    has("outline-color", "#0f0", |s| {
        matches!(s, Setter::OutlineColor(_))
    });
    has(
        "outline-offset",
        "2px",
        |s| matches!(s, Setter::OutlineOffset(v) if *v == 2.0),
    );
    // regression guard: `try_length` consumes a bare `auto` keyword as
    // `LengthValue::Auto` before the ident/style check ever sees it --
    // the shorthand must still recognize it as `outline-style: auto`,
    // not silently drop it.
    has("outline", "2px auto #ff00ff", |s| {
        matches!(s, Setter::OutlineStyle(BorderStyle::Solid))
    });

    // shorthand: `<width> || <style> || <color>`, any order
    let s = parse("outline", "2px solid #ff0000");
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::OutlineWidth(w) if *w == 2.0))
    );
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::OutlineStyle(BorderStyle::Solid)))
    );
    assert!(
        s.iter().any(
            |x| matches!(x, Setter::OutlineColor(c) if *c == rwg_value::Color::rgb(255, 0, 0))
        )
    );
    // `thin`/`medium`/`thick` keyword widths, and out-of-order fields
    has(
        "outline",
        "dotted thick",
        |s| matches!(s, Setter::OutlineWidth(w) if *w == 5.0),
    );
}

#[test]
fn overflow_zindex_flex_align() {
    let s = parse("overflow", "hidden");
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::OverflowX(Overflow::Hidden)))
    );
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::OverflowY(Overflow::Hidden)))
    );
    has("overflow", "hidden scroll", |s| {
        matches!(s, Setter::OverflowY(Overflow::Scroll))
    });
    has("overflow-x", "auto", |s| {
        matches!(s, Setter::OverflowX(Overflow::Auto))
    });
    has("overflow-y", "clip", |s| {
        matches!(s, Setter::OverflowY(Overflow::Clip))
    });
    has("z-index", "5", |s| matches!(s, Setter::ZIndex(Some(5))));
    has("z-index", "auto", |s| matches!(s, Setter::ZIndex(None)));
    has("flex-direction", "column", |s| {
        matches!(s, Setter::FlexDirection(FlexDirection::Column))
    });
    has("flex-wrap", "wrap", |s| {
        matches!(s, Setter::FlexWrap(FlexWrap::Wrap))
    });
    has(
        "flex-grow",
        "2",
        |s| matches!(s, Setter::FlexGrow(g) if *g == 2.0),
    );
    has(
        "flex-shrink",
        "0",
        |s| matches!(s, Setter::FlexShrink(g) if *g == 0.0),
    );
    has("flex-basis", "auto", |s| {
        matches!(s, Setter::FlexBasis(LengthValue::Auto))
    });
    has("order", "-1", |s| matches!(s, Setter::Order(-1)));
    has("justify-content", "space-between", |s| {
        matches!(s, Setter::JustifyContent(AlignKind::SpaceBetween))
    });
    has("align-items", "center", |s| {
        matches!(s, Setter::AlignItems(AlignKind::Center))
    });
    has("align-self", "flex-end", |s| {
        matches!(s, Setter::AlignSelf(AlignKind::FlexEnd))
    });
    has("align-content", "stretch", |s| {
        matches!(s, Setter::AlignContent(AlignKind::Stretch))
    });
    has("row-gap", "4px", |s| {
        matches!(s, Setter::RowGap(LengthValue::Dip(4.0)))
    });
    has("column-gap", "8px", |s| {
        matches!(s, Setter::ColumnGap(LengthValue::Dip(8.0)))
    });
    // `flex: none` / `flex: auto`
    has(
        "flex",
        "none",
        |s| matches!(s, Setter::FlexGrow(g) if *g == 0.0),
    );
    has(
        "flex",
        "auto",
        |s| matches!(s, Setter::FlexGrow(g) if *g == 1.0),
    );
}

#[test]
fn text_font_paint_properties() {
    has("color", "rgb(1,2,3)", |s| matches!(s, Setter::Color(_)));
    has("background-color", "#abc", |s| {
        matches!(s, Setter::BackgroundColor(_))
    });
    // `background` shorthand: pull out the colour, stash the rest raw
    let s = parse("background", "#fff url(x) no-repeat");
    assert!(s.iter().any(|x| matches!(x, Setter::BackgroundColor(_))));
    assert!(
        s.iter()
            .any(|x| matches!(x, Setter::Raw(k, _) if k == "background"))
    );
    has(
        "font-family",
        "Segoe UI, sans-serif",
        |s| matches!(s, Setter::FontFamily(f) if f.contains("Segoe")),
    );
    has("font-size", "large", |s| matches!(s, Setter::FontSize(_)));
    has("font-size", "120%", |s| matches!(s, Setter::FontSize(_)));
    has("font-size", "smaller", |s| {
        matches!(s, Setter::FontSize(LengthValue::Em(_)))
    });
    has("font-weight", "bold", |s| {
        matches!(s, Setter::FontWeight(700))
    });
    has("font-weight", "300", |s| {
        matches!(s, Setter::FontWeight(300))
    });
    has("font-style", "italic", |s| {
        matches!(s, Setter::FontStyleP(FontStyle::Italic))
    });
    has("line-height", "normal", |s| {
        matches!(s, Setter::LineHeightP(LineHeight::Normal))
    });
    has("line-height", "1.5", |s| {
        matches!(s, Setter::LineHeightP(LineHeight::Number(_)))
    });
    has("line-height", "20px", |s| {
        matches!(s, Setter::LineHeightP(LineHeight::Length(_)))
    });
    has("text-align", "center", |s| {
        matches!(s, Setter::TextAlign(TextAlign::Center))
    });
    has("white-space", "pre-wrap", |s| {
        matches!(s, Setter::WhiteSpace(WhiteSpace::PreWrap))
    });
    has("letter-spacing", "normal", |s| {
        matches!(s, Setter::LetterSpacing(LengthValue::Dip(0.0)))
    });
    has("letter-spacing", "2px", |s| {
        matches!(s, Setter::LetterSpacing(LengthValue::Dip(2.0)))
    });
    has(
        "opacity",
        "0.5",
        |s| matches!(s, Setter::Opacity(o) if *o == 0.5),
    );
    has(
        "opacity",
        "50%",
        |s| matches!(s, Setter::Opacity(o) if *o == 0.5),
    );
    has("visibility", "hidden", |s| {
        matches!(s, Setter::Visibility(Visibility::Hidden))
    });
    has("visibility", "collapse", |s| {
        matches!(s, Setter::Visibility(Visibility::Collapse))
    });
    has("pointer-events", "none", |s| {
        matches!(s, Setter::PointerEvents(PointerEvents::None))
    });
    has("pointer-events", "visiblePainted", |s| {
        matches!(s, Setter::PointerEvents(PointerEvents::Auto))
    });
    has(
        "cursor",
        "pointer",
        |s| matches!(s, Setter::Cursor(Some(c)) if c == "pointer"),
    );
    has("cursor", "auto", |s| matches!(s, Setter::Cursor(None)));
}

#[test]
fn min_max_clamp_compute_lengths() {
    let w = |v: &str| match parse("width", v).as_slice() {
        [Setter::Width(l)] => Some(*l),
        [] => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(w("max(10px, 20px)"), Some(LengthValue::Dip(20.0)));
    assert_eq!(w("min(3em, 2em)"), Some(LengthValue::Em(2.0)));
    assert_eq!(w("clamp(10px, 50px, 30px)"), Some(LengthValue::Dip(30.0)));
    assert_eq!(w("calc(100% / 4)"), Some(LengthValue::Percent(25.0)));
    // undecidable before `em` resolves: left to the cascade (ADR-0079)
    assert!(matches!(
        parse("width", "max(10px, 2em)").as_slice(),
        [Setter::Pending(..)]
    ));
    // shorthands take them too
    let p = parse("padding", "max(1px, 4px)");
    assert_eq!(p.len(), 4);
    assert!(
        p.iter()
            .all(|s| matches!(s, Setter::Padding(_, LengthValue::Dip(4.0)))),
        "{p:?}"
    );
}

/// The `font` shorthand (ADR-0121): every longhand set, the omitted
/// ones to `normal`; system fonts; invalid without a size and a family.
/// ADR-0130: a child that sets its own property copies the set's
/// pointers, not its strings; the parent's set is untouched.
#[test]
fn custom_props_fork_shares_the_strings() {
    let mut parent = CustomProps::default();
    parent.set("--long", &"x".repeat(200));
    parent.set("--gap", "4px");
    let mut child = parent.clone();
    child.set("--gap", "8px");
    child.set("--own", "1");
    assert_eq!(parent.get("--gap"), Some("4px"));
    assert_eq!(parent.get("--own"), None);
    assert_eq!(child.get("--gap"), Some("8px"));
    let (p, c) = (parent.as_slice(), child.as_slice());
    assert!(
        std::rc::Rc::ptr_eq(&p[0].1, &c[0].1),
        "--long shared, not copied"
    );
    assert!(std::rc::Rc::ptr_eq(&p[0].0, &c[0].0), "and its name");
}

#[test]
fn font_shorthand() {
    let f = |v: &str| parse("font", v);
    let has =
        |d: &[Setter], want: Setter| d.iter().any(|x| format!("{x:?}") == format!("{want:?}"));
    let d = f("italic bold 14px/1.5 \"Segoe UI\", sans-serif");
    assert!(has(&d, Setter::FontStyleP(FontStyle::Italic)));
    assert!(has(&d, Setter::FontWeight(700)));
    assert!(has(&d, Setter::FontSize(LengthValue::Dip(14.0))));
    assert!(has(&d, Setter::LineHeightP(LineHeight::Number(1.5))));
    assert!(d.iter().any(|s| matches!(s, Setter::FontFamily(f)
        if f.contains("Segoe UI") && f.contains("sans-serif"))));

    let d = f("12px serif");
    assert!(has(&d, Setter::FontStyleP(FontStyle::Normal)), "reset");
    assert!(has(&d, Setter::FontWeight(400)), "reset");
    assert!(has(&d, Setter::LineHeightP(LineHeight::Normal)), "reset");

    let d = f("600 small-caps large/20px monospace");
    assert!(has(&d, Setter::FontWeight(600)));
    assert!(has(&d, Setter::FontSize(LengthValue::Dip(18.0))));
    assert!(has(
        &d,
        Setter::LineHeightP(LineHeight::Length(LengthValue::Dip(20.0)))
    ));

    assert!(has(&f("0 serif"), Setter::FontSize(LengthValue::Dip(0.0))));
    assert!(has(&f("menu"), Setter::FontFamily("system-ui".into())));
    assert!(has(
        &f("2em/normal Arial"),
        Setter::FontSize(LengthValue::Em(2.0))
    ));
    for bad in ["bold", "14px", "serif 14px", "bold italic"] {
        assert!(f(bad).is_empty(), "{bad}");
    }
}

#[test]
fn interpolate_size_values() {
    let k = |v: &str| match parse("interpolate-size", v).as_slice() {
        [Setter::InterpolateSize(k)] => Some(*k),
        [] => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(k("allow-keywords"), Some(true));
    assert_eq!(k("numeric-only"), Some(false));
    assert_eq!(k("auto"), None);
}

#[test]
fn text_overflow_values() {
    use super::TextOverflow;
    for (value, expected) in [
        ("clip", TextOverflow::Clip),
        ("ELLIPSIS", TextOverflow::Ellipsis),
    ] {
        assert!(
            matches!(parse("text-overflow", value).as_slice(), [Setter::TextOverflow(v)] if *v == expected)
        );
    }
    for bad in ["", "auto", "clip ellipsis", "ellipsis 1px", "ellipsis,"] {
        assert!(parse("text-overflow", bad).is_empty(), "{bad}");
    }
}

#[test]
fn scrollbar_drag_values() {
    use super::ScrollbarDrag;
    for (value, mode) in [
        ("live", ScrollbarDrag::Live),
        (" DEFERRED ", ScrollbarDrag::Deferred),
    ] {
        assert!(matches!(
            parse("scrollbar-drag", value).as_slice(),
            [Setter::ScrollbarDrag(m)] if *m == mode
        ));
    }
    for bad in ["", "auto", "live deferred", "deferred 120ms", "live,"] {
        assert!(parse("scrollbar-drag", bad).is_empty(), "{bad}");
    }
}

#[test]
fn scrollbar_reveal_values() {
    use super::ScrollbarReveal as R;
    let r = |v: &str| match parse("scrollbar-reveal", v).as_slice() {
        [Setter::ScrollbarReveal(r)] => Some(*r),
        [] => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(r("edge"), Some(R::Edge));
    assert_eq!(r("hover"), Some(R::Hover));
    assert_eq!(r("scroll"), Some(R::Scroll));
    assert_eq!(r("ALWAYS"), Some(R::Always));
    for bad in ["", "never", "edge hover"] {
        assert_eq!(r(bad), None, "{bad}");
    }
}

#[test]
fn scrollbar_gutter_values() {
    use super::ScrollbarGutter as G;
    let g = |v: &str| match parse("scrollbar-gutter", v).as_slice() {
        [Setter::ScrollbarGutter(g)] => Some(*g),
        [] => None,
        other => panic!("{other:?}"),
    };
    assert_eq!(g("auto"), Some(G::Auto));
    assert_eq!(g("stable"), Some(G::Stable));
    assert_eq!(g("stable both-edges"), Some(G::StableBothEdges));
    assert_eq!(g("both-edges stable"), Some(G::StableBothEdges));
    assert_eq!(g("predict"), Some(G::Predict));
    assert_eq!(g("OVERLAY"), Some(G::Overlay));
    for bad in [
        "both-edges",
        "auto both-edges",
        "stable stable",
        "overlay both-edges",
        "1px",
    ] {
        assert_eq!(g(bad), None, "{bad}");
    }
}

#[test]
fn scrollbar_gutter_transitions_invalidate_layout() {
    use super::ScrollbarGutter as G;
    let modes = [
        G::Auto,
        G::Stable,
        G::StableBothEdges,
        G::Predict,
        G::Overlay,
    ];
    for old in modes {
        for new in modes {
            let mut a = ComputedStyle::initial();
            a.rare_mut().scrollbar_gutter = old;
            let mut b = a.clone();
            b.rare_mut().scrollbar_gutter = new;
            let expected = (old != new).then_some(ChangeKind::Layout);
            assert_eq!(a.diff_kind(&b), expected, "{old:?} -> {new:?}");
        }
    }
}

#[test]
fn calc_in_number_properties() {
    let one = |n: &str, v: &str| parse(n, v).into_iter().next();
    assert!(matches!(one("opacity", "calc(1 / 4)"), Some(Setter::Opacity(v)) if v == 0.25));
    assert!(matches!(one("opacity", "calc(100% / 2)"), Some(Setter::Opacity(v)) if v == 0.5));
    assert!(matches!(
        one("z-index", "max(1, 2.6)"),
        Some(Setter::ZIndex(Some(3)))
    ));
    assert!(matches!(
        one("order", "calc(-1 * 2)"),
        Some(Setter::Order(-2))
    ));
    assert!(matches!(one("flex-grow", "calc(1 + 1)"), Some(Setter::FlexGrow(v)) if v == 2.0));
    assert!(matches!(
        one("font-weight", "calc(400 + 300)"),
        Some(Setter::FontWeight(700))
    ));
    assert!(matches!(
        one("line-height", "calc(1.2 * 1.25)"),
        Some(Setter::LineHeightP(LineHeight::Number(v))) if v == 1.5
    ));
    // not a number: dropped, not the first number inside
    assert!(one("opacity", "calc(1px)").is_none());
    assert!(one("z-index", "calc(2 * 3px)").is_none());
}

#[test]
fn a_function_no_registry_knows_is_deferred_to_the_cascade() {
    let pending = |n: &str, v: &str| match parse(n, v).as_slice() {
        [Setter::Pending(n, v)] => (n.clone(), v.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        pending("color", "brand()"),
        ("color".into(), "brand()".into())
    );
    assert_eq!(
        pending("Width", " gap() "),
        ("width".into(), "gap()".into())
    );
    // the grammars' own functions aren't "unknown"
    #[cfg(feature = "grid")]
    assert!(matches!(
        parse("grid-template-columns", "repeat(2, 1fr)")[0],
        Setter::GridTemplateColumns(_)
    ));
    // a raw-bag property keeps its text
    assert!(matches!(parse("-x-thing", "brand()")[0], Setter::Raw(..)));
}

#[test]
#[cfg(feature = "grid")]
fn grid_template_and_placement_parse() {
    use super::{GridAutoFlow, GridPlacement, TrackSize};
    // an unknown track token drops the whole declaration
    assert!(parse("grid-template-columns", "1fr [x] 2fr").is_empty());

    let cols = match &parse("grid-template-columns", "1fr 200px 2fr auto")[0] {
        Setter::GridTemplateColumns(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        cols,
        vec![
            TrackSize::Fr(1.0),
            TrackSize::Len(LengthValue::Dip(200.0)),
            TrackSize::Fr(2.0),
            TrackSize::Auto,
        ]
    );

    // calc() is one track, inside repeat() too
    let cols = match &parse(
        "grid-template-columns",
        "calc(50% - 10px) repeat(2, calc(1px * 3)) 1fr",
    )[0]
    {
        Setter::GridTemplateColumns(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        cols,
        vec![
            TrackSize::Len(LengthValue::calc(-10.0, 50.0).unwrap()),
            TrackSize::Len(LengthValue::Dip(3.0)),
            TrackSize::Len(LengthValue::Dip(3.0)),
            TrackSize::Fr(1.0),
        ]
    );

    // repeat() is expanded inline
    let r = match &parse("grid-template-rows", "repeat(3, 1fr) 40px")[0] {
        Setter::GridTemplateRows(v) => v.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        r,
        vec![
            TrackSize::Fr(1.0),
            TrackSize::Fr(1.0),
            TrackSize::Fr(1.0),
            TrackSize::Len(LengthValue::Dip(40.0)),
        ]
    );
    // `none` -> empty list
    assert!(matches!(
        &parse("grid-template-columns", "none")[0],
        Setter::GridTemplateColumns(v) if v.is_empty()
    ));

    has("grid-auto-flow", "column dense", |s| {
        matches!(s, Setter::GridAutoFlow(GridAutoFlow::ColumnDense))
    });
    has("grid-auto-flow", "dense", |s| {
        matches!(s, Setter::GridAutoFlow(GridAutoFlow::RowDense))
    });

    has("grid-column", "2 / span 3", |s| {
        matches!(
            s,
            Setter::GridColumn(gl)
                if gl.start == GridPlacement::Line(2) && gl.end == GridPlacement::Span(3)
        )
    });
    has("grid-row", "span 2", |s| {
        matches!(
            s,
            Setter::GridRow(gl) if gl.start == GridPlacement::Span(2) && gl.end == GridPlacement::Auto
        )
    });
    has("grid-column", "auto", |s| {
        matches!(
            s,
            Setter::GridColumn(gl) if gl.start == GridPlacement::Auto
        )
    });
    // line 0 is invalid -> no setter
    assert!(parse("grid-column", "0").is_empty());
}

#[test]
fn what_contains_fixed_boxes() {
    let cs = |k: &str, v: &str| {
        let mut s = ComputedStyle::initial();
        s.rare_mut().raw.push((k.to_string(), v.to_string()));
        s
    };
    for (k, v) in [
        ("transform", "translateX(0)"),
        ("perspective", "100px"),
        ("filter", "blur(1px)"),
        ("backdrop-filter", "blur(1px)"),
        ("contain", "layout"),
        ("contain", "size strict"),
        ("will-change", "opacity, transform"),
    ] {
        assert!(cs(k, v).contains_fixed(), "{k}: {v}");
    }
    for (k, v) in [
        ("transform", "none"),
        ("filter", "NONE"),
        ("contain", "size"),
        ("will-change", "opacity"),
        ("box-shadow", "0 0 1px"),
    ] {
        assert!(!cs(k, v).contains_fixed(), "{k}: {v}");
    }
    assert!(!ComputedStyle::initial().contains_fixed());
}

#[test]
fn deferred_props_go_to_raw_bag() {
    for p in [
        "box-shadow",
        "text-shadow",
        "background-image",
        "transform",
        "filter",
        "text-decoration",
        "object-fit",
        "user-select",
        "clip-path",
    ] {
        has(
            p,
            "some value",
            |s| matches!(s, Setter::Raw(k, _) if k == p),
        );
    }
    // a genuinely unknown property also goes raw
    has(
        "-x-madeup",
        "1",
        |s| matches!(s, Setter::Raw(k, _) if k == "-x-madeup"),
    );
    // a CSS-wide keyword on a raw property copies its raw text (ADR-0123)
    assert!(matches!(
        parse("frobnicate", "inherit").as_slice(),
        [Setter::Global(n, crate::global::GlobalKeyword::Inherit)] if n == "frobnicate"
    ));
}

#[test]
fn computed_style_initial_inherit_diff_fingerprint() {
    let base = ComputedStyle::initial();
    assert_eq!(base.diff_kind(&base), None);

    // inherit_from copies the inheritable subset, resets the rest
    let mut parent = ComputedStyle::initial();
    parent.color = Color::rgb(1, 2, 3);
    parent.font_size = 32.0;
    parent.background_color = Color::rgb(9, 9, 9); // NOT inherited
    parent.rare_mut().behavior = smallvec::smallvec![Yarn::from_static("x")]; // NOT inherited
    parent.rare_mut().app_region = AppRegion::Drag; // NOT inherited (ADR-0058)
    let child = ComputedStyle::inherit_from(&parent);
    assert_eq!(child.color, Color::rgb(1, 2, 3));
    assert_eq!(child.font_size, 32.0);
    assert_eq!(child.background_color, Color::TRANSPARENT);
    assert!(child.rare().behavior.is_empty());
    assert_eq!(child.rare().app_region, AppRegion::None);

    // Paint-only vs Layout classification
    let mut paint = base.clone();
    paint.background_color = Color::rgb(1, 1, 1);
    assert_eq!(base.diff_kind(&paint), Some(ChangeKind::Paint));
    let mut layout = base.clone();
    layout.width = LengthValue::Dip(5.0);
    assert_eq!(base.diff_kind(&layout), Some(ChangeKind::Layout));
    let mut bhv = base.clone();
    bhv.rare_mut().behavior = smallvec::smallvec![Yarn::from_static("checkbox")];
    assert_eq!(base.diff_kind(&bhv), Some(ChangeKind::Layout));
    // container-type/-name (ADR-0054): becoming a query container can
    // move descendant geometry (a `cq*` unit resolving differently), so
    // this is a Layout change too, not just Paint.
    let mut container_type = base.clone();
    container_type.rare_mut().container_type = ContainerType::InlineSize;
    assert_eq!(base.diff_kind(&container_type), Some(ChangeKind::Layout));
    let mut container_name = base.clone();
    container_name.rare_mut().container_name = Some(Yarn::from_static("sidebar"));
    assert_eq!(base.diff_kind(&container_name), Some(ChangeKind::Layout));

    // fingerprint: stable for equal, differs when a hashed field moves
    assert_eq!(base.fingerprint(), base.clone().fingerprint());
    assert_ne!(base.fingerprint(), layout.fingerprint());
    assert_ne!(base.fingerprint(), bhv.fingerprint());

    // raw_get / custom_get
    let mut s = base;
    s.rare_mut()
        .raw
        .push(("box-shadow".into(), "0 0 1px".into()));
    s.custom.set("--brand", "#08f");
    assert_eq!(s.raw_get("box-shadow"), Some("0 0 1px"));
    assert_eq!(s.raw_get("missing"), None);
    assert_eq!(s.custom_get("--brand"), Some("#08f"));
}

#[test]
fn line_height_px_variants() {
    let mut s = ComputedStyle::initial();
    s.font_size = 10.0;
    s.line_height = LineHeight::Normal;
    assert_eq!(s.line_height_px(), 12.0);
    s.line_height = LineHeight::Number(2.0);
    assert_eq!(s.line_height_px(), 20.0);
    s.line_height = LineHeight::Length(LengthValue::Dip(15.0));
    assert_eq!(s.line_height_px(), 15.0);
    s.line_height = LineHeight::Length(LengthValue::Em(3.0));
    assert_eq!(s.line_height_px(), 30.0);
    s.line_height = LineHeight::Length(LengthValue::Percent(50.0)); // unsupported -> normal
    assert_eq!(s.line_height_px(), 12.0);
}
