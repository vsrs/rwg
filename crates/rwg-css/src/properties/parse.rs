//! Parsing a declaration into longhands: the value grammar of every
//! property and the shorthands' expansion.

use super::*;
use rwg_value::names::ident;

/// Parse `name: value` into zero or more longhand setters. Unknown properties
/// become `Setter::Raw`. `important` is passed through.
///
/// A typed property becomes `Setter::Pending`, parsed again by the cascade,
/// when its value calls a function the active registry doesn't know (one a
/// host registered on its `Document`, ADR-0075) or a `calc()` / `min()` /
/// `max()` / `clamp()` mixing units only the cascade can resolve
/// (ADR-0079). Raw-bag properties keep their text as is.
pub fn parse_declaration(
    name: &str,
    value_src: &str,
    important: bool,
    out: &mut Vec<LonghandDecl>,
) {
    let start = out.len();
    crate::calc::take_deferred();
    parse_declaration_now(name, value_src, important, out);
    let needs_cascade = crate::calc::take_deferred();
    let typed = !out[start..].iter().any(|d| {
        matches!(
            d.setter,
            Setter::Raw(..) | Setter::Custom(..) | Setter::Pending(..)
        )
    });
    if typed && (needs_cascade || calls_an_unknown_function(value_src)) {
        out.truncate(start);
        out.push(LonghandDecl {
            setter: Setter::Pending(
                name.trim().to_ascii_lowercase(),
                value_src.trim().to_string(),
            ),
            important,
        });
    }
}

/// Functions the typed property grammars parse themselves rather than
/// through a registry (`var()` is deferred on its own, ADR-0073). A name
/// missing here only costs a needless deferral, never a wrong value.
const GRAMMAR_FUNCTIONS: &[&str] = &[
    ident::URL,
    ident::VAR,
    "repeat",
    // timing functions (ADR-0093)
    "cubic-bezier",
    "steps",
    "linear",
];

/// Does `value` call a function neither the property grammars nor the
/// active registry know?
fn calls_an_unknown_function(value: &str) -> bool {
    if !value.contains('(') {
        return false;
    }
    let registry = crate::functions::active_registry();
    tokenize(value).iter().any(|t| {
        matches!(t, Token::Function(n)
            if !GRAMMAR_FUNCTIONS.iter().any(|g| n.eq_ignore_ascii_case(g))
                && !crate::calc::is_math_function(n)
                && !registry.contains(n))
    })
}

fn parse_declaration_now(
    name: &str,
    value_src: &str,
    important: bool,
    out: &mut Vec<LonghandDecl>,
) {
    let name_l = name.trim().to_ascii_lowercase();
    let toks = tokenize(value_src);
    let push = |out: &mut Vec<LonghandDecl>, s: Setter| {
        out.push(LonghandDecl {
            setter: s,
            important,
        });
    };

    if let Some(cn) = name_l.strip_prefix("--") {
        push(
            out,
            Setter::Custom(format!("--{cn}"), value_src.trim().to_string()),
        );
        return;
    }
    if value_src.contains("var(") {
        push(
            out,
            Setter::Pending(name_l.clone(), value_src.trim().to_string()),
        );
        return;
    }

    // a CSS-wide keyword as the whole value: one `Global` per longhand the
    // property covers (ADR-0123)
    if let [Token::Ident(w)] = toks
        .iter()
        .filter(|t| !matches!(t, Token::Whitespace))
        .collect::<SmallVec<[&Token; 2]>>()
        .as_slice()
        && let Some(g) = crate::global::GlobalKeyword::parse(w)
    {
        for l in crate::global::longhands(&name_l) {
            push(out, Setter::Global(l.to_string(), g));
        }
        return;
    }

    #[cfg(feature = "tree")]
    if matches!(
        name_l.as_str(),
        ident::TREE_SELECTION_AREA
            | ident::TREE_HIT_AREA
            | ident::TREE_EXPAND_TRIGGER
            | ident::TREE_LINES
    ) {
        push(
            out,
            Setter::Raw(name_l, value_src.trim().to_ascii_lowercase()),
        );
        return;
    }

    // handle global keywords uniformly for the simple cases
    let global = single_ident(&toks);
    let is_global = matches!(
        global.as_deref(),
        Some("inherit") | Some("initial") | Some("unset") | Some("revert")
    );

    match name_l.as_str() {
        "display" => {
            // `list-item` is a block with a marker (ADR-0172)
            if idents(&toks).as_slice() == ["list-item"] {
                push(out, Setter::Display(Display::Block));
                push(out, Setter::ListItem(true));
            } else if let Some(v) = parse_display(&toks) {
                push(out, Setter::Display(v));
                push(out, Setter::ListItem(false));
            }
        }
        "list-style-type" => {
            if let [k] = idents(&toks).as_slice()
                && let Some(t) = ListStyleType::from_keyword(k)
            {
                push(out, Setter::ListStyleType(t));
            }
        }
        "list-style-position" => {
            if let [k] = idents(&toks).as_slice()
                && let Some(p) = ListStylePosition::from_keyword(k)
            {
                push(out, Setter::ListStylePosition(p));
            }
        }
        "interactivity" => {
            if let [k] = idents(&toks).as_slice()
                && let Some(i) = Interactivity::from_keyword(k)
            {
                push(out, Setter::Interactivity(i));
            }
        }
        // the type and the position, each initial when left out; an image
        // isn't modelled (its `url()` is skipped)
        "list-style" => {
            let ids = idents(&toks);
            let t = ids.iter().find_map(|k| ListStyleType::from_keyword(k));
            let p = ids.iter().find_map(|k| ListStylePosition::from_keyword(k));
            let known = ids.iter().all(|k| {
                ListStyleType::from_keyword(k).is_some()
                    || ListStylePosition::from_keyword(k).is_some()
            });
            if known && (t.is_some() || p.is_some()) {
                push(out, Setter::ListStyleType(t.unwrap_or_default()));
                push(out, Setter::ListStylePosition(p.unwrap_or_default()));
            }
        }
        ident::POSITION => {
            if let Some(v) = parse_position(&toks) {
                push(out, Setter::Position(v));
            }
        }
        "box-sizing" => match global.as_deref() {
            Some("border-box") => push(out, Setter::BoxSizing(BoxSizing::BorderBox)),
            Some("content-box") => push(out, Setter::BoxSizing(BoxSizing::ContentBox)),
            _ => {}
        },
        ident::WIDTH => size1(&toks)
            .map(|l| push(out, Setter::Width(l)))
            .unwrap_or(()),
        ident::HEIGHT => size1(&toks)
            .map(|l| push(out, Setter::Height(l)))
            .unwrap_or(()),
        // rwg's own (ADR-0217): `size: <width> [<height>]`, one value for
        // both; a host function may answer both (an array of two sizes)
        ident::SIZE => {
            let mut p = ValueParser::new(&toks);
            if let Some((w, pair)) = p.try_size_or_pair() {
                let h = match pair {
                    Some(h) => Some(h),
                    None => Some(p.try_size().unwrap_or(w)),
                };
                if let Some(h) = h
                    && p.at_end()
                {
                    push(out, Setter::Width(w));
                    push(out, Setter::Height(h));
                }
            }
        }
        "min-width" => size1(&toks)
            .map(|l| push(out, Setter::MinWidth(l)))
            .unwrap_or(()),
        "min-height" => size1(&toks)
            .map(|l| push(out, Setter::MinHeight(l)))
            .unwrap_or(()),
        // `none` is no limit: the initial value (`Auto` here)
        "max-width" => max_size1(&toks)
            .map(|l| push(out, Setter::MaxWidth(l)))
            .unwrap_or(()),
        "max-height" => max_size1(&toks)
            .map(|l| push(out, Setter::MaxHeight(l)))
            .unwrap_or(()),

        "top" => len1(&toks)
            .map(|l| push(out, Setter::Inset(Side::Top, l)))
            .unwrap_or(()),
        "right" => len1(&toks)
            .map(|l| push(out, Setter::Inset(Side::Right, l)))
            .unwrap_or(()),
        "bottom" => len1(&toks)
            .map(|l| push(out, Setter::Inset(Side::Bottom, l)))
            .unwrap_or(()),
        "left" => len1(&toks)
            .map(|l| push(out, Setter::Inset(Side::Left, l)))
            .unwrap_or(()),
        "inset" => {
            if let Some(q) = parse_box_lengths(&toks) {
                push(out, Setter::Inset(Side::Top, q[0]));
                push(out, Setter::Inset(Side::Right, q[1]));
                push(out, Setter::Inset(Side::Bottom, q[2]));
                push(out, Setter::Inset(Side::Left, q[3]));
            }
        }

        "margin" => expand_box(&toks, out, important, Setter::Margin),
        "padding" => expand_box(&toks, out, important, Setter::Padding),
        "margin-top" => len1(&toks)
            .map(|l| push(out, Setter::Margin(Side::Top, l)))
            .unwrap_or(()),
        "margin-right" => len1(&toks)
            .map(|l| push(out, Setter::Margin(Side::Right, l)))
            .unwrap_or(()),
        "margin-bottom" => len1(&toks)
            .map(|l| push(out, Setter::Margin(Side::Bottom, l)))
            .unwrap_or(()),
        "margin-left" => len1(&toks)
            .map(|l| push(out, Setter::Margin(Side::Left, l)))
            .unwrap_or(()),
        "padding-top" => len1(&toks)
            .map(|l| push(out, Setter::Padding(Side::Top, l)))
            .unwrap_or(()),
        "padding-right" => len1(&toks)
            .map(|l| push(out, Setter::Padding(Side::Right, l)))
            .unwrap_or(()),
        "padding-bottom" => len1(&toks)
            .map(|l| push(out, Setter::Padding(Side::Bottom, l)))
            .unwrap_or(()),
        "padding-left" => len1(&toks)
            .map(|l| push(out, Setter::Padding(Side::Left, l)))
            .unwrap_or(()),

        "border" => expand_border_shorthand(
            &toks,
            out,
            important,
            &[Side::Top, Side::Right, Side::Bottom, Side::Left],
        ),
        "border-top" => expand_border_shorthand(&toks, out, important, &[Side::Top]),
        "border-right" => expand_border_shorthand(&toks, out, important, &[Side::Right]),
        "border-bottom" => expand_border_shorthand(&toks, out, important, &[Side::Bottom]),
        "border-left" => expand_border_shorthand(&toks, out, important, &[Side::Left]),
        "border-width" => {
            if let Some(q) = parse_box_lengths(&toks) {
                for (s, l) in [Side::Top, Side::Right, Side::Bottom, Side::Left]
                    .into_iter()
                    .zip(q)
                {
                    push(
                        out,
                        Setter::BorderWidth(s, l.resolve_px_absolute().unwrap_or(0.0)),
                    );
                }
            }
        }
        "border-style" => {
            let styles = parse_side_idents(&toks, parse_border_style);
            for (s, v) in [Side::Top, Side::Right, Side::Bottom, Side::Left]
                .into_iter()
                .zip(styles)
            {
                if let Some(v) = v {
                    push(out, Setter::BorderStyleSide(s, v));
                }
            }
        }
        "border-color" => {
            let colors = parse_side_colors(&toks);
            for (s, v) in [Side::Top, Side::Right, Side::Bottom, Side::Left]
                .into_iter()
                .zip(colors)
            {
                match v {
                    Some(Some(c)) => push(out, Setter::BorderColorSide(s, c)),
                    Some(None) => push(out, Setter::CurrentColor(current_color::border(s))),
                    None => {}
                }
            }
        }
        "border-top-width" => num_px(&toks)
            .map(|v| push(out, Setter::BorderWidth(Side::Top, v)))
            .unwrap_or(()),
        "border-right-width" => num_px(&toks)
            .map(|v| push(out, Setter::BorderWidth(Side::Right, v)))
            .unwrap_or(()),
        "border-bottom-width" => num_px(&toks)
            .map(|v| push(out, Setter::BorderWidth(Side::Bottom, v)))
            .unwrap_or(()),
        "border-left-width" => num_px(&toks)
            .map(|v| push(out, Setter::BorderWidth(Side::Left, v)))
            .unwrap_or(()),
        "border-top-style" => parse_border_style_kw(&toks)
            .map(|v| push(out, Setter::BorderStyleSide(Side::Top, v)))
            .unwrap_or(()),
        "border-right-style" => parse_border_style_kw(&toks)
            .map(|v| push(out, Setter::BorderStyleSide(Side::Right, v)))
            .unwrap_or(()),
        "border-bottom-style" => parse_border_style_kw(&toks)
            .map(|v| push(out, Setter::BorderStyleSide(Side::Bottom, v)))
            .unwrap_or(()),
        "border-left-style" => parse_border_style_kw(&toks)
            .map(|v| push(out, Setter::BorderStyleSide(Side::Left, v)))
            .unwrap_or(()),
        "border-top-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::BorderColorSide(Side::Top, c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::BORDER_TOP)),
            None => {}
        },
        "border-right-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::BorderColorSide(Side::Right, c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::BORDER_RIGHT)),
            None => {}
        },
        "border-bottom-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::BorderColorSide(Side::Bottom, c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::BORDER_BOTTOM)),
            None => {}
        },
        "border-left-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::BorderColorSide(Side::Left, c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::BORDER_LEFT)),
            None => {}
        },
        "border-radius" => {
            if let Some(r) = parse_border_radius(&toks) {
                push(out, Setter::BorderRadius(r));
            }
        }
        // one corner; an elliptical second radius is dropped (ADR-0115)
        "border-top-left-radius" => len1(&toks)
            .map(|l| push(out, Setter::BorderCornerRadius(0, l)))
            .unwrap_or(()),
        "border-top-right-radius" => len1(&toks)
            .map(|l| push(out, Setter::BorderCornerRadius(1, l)))
            .unwrap_or(()),
        "border-bottom-right-radius" => len1(&toks)
            .map(|l| push(out, Setter::BorderCornerRadius(2, l)))
            .unwrap_or(()),
        "border-bottom-left-radius" => len1(&toks)
            .map(|l| push(out, Setter::BorderCornerRadius(3, l)))
            .unwrap_or(()),

        // ADR-0056: unlike `border`, `outline` has no sides -- one uniform
        // ring outside the border box.
        "outline" => expand_outline_shorthand(&toks, out, important),
        "outline-width" => num_px(&toks)
            .map(|v| push(out, Setter::OutlineWidth(v)))
            .unwrap_or(()),
        "outline-style" => single_ident(&toks)
            .and_then(|s| parse_outline_style(&s))
            .map(|v| push(out, Setter::OutlineStyle(v)))
            .unwrap_or(()),
        "outline-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::OutlineColor(c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::OUTLINE)),
            None => {}
        },
        "outline-offset" => num_px(&toks)
            .map(|v| push(out, Setter::OutlineOffset(v)))
            .unwrap_or(()),

        "overflow" => {
            let parts: Vec<Overflow> = idents(&toks)
                .iter()
                .filter_map(|s| parse_overflow(s))
                .collect();
            match parts.len() {
                1 => {
                    push(out, Setter::OverflowX(parts[0]));
                    push(out, Setter::OverflowY(parts[0]));
                }
                n if n >= 2 => {
                    push(out, Setter::OverflowX(parts[0]));
                    push(out, Setter::OverflowY(parts[1]));
                }
                _ => {}
            }
        }
        "overflow-x" => single_ident(&toks)
            .and_then(|s| parse_overflow(&s))
            .map(|v| push(out, Setter::OverflowX(v)))
            .unwrap_or(()),
        "overflow-y" => single_ident(&toks)
            .and_then(|s| parse_overflow(&s))
            .map(|v| push(out, Setter::OverflowY(v)))
            .unwrap_or(()),
        "z-index" => {
            if global.as_deref() == Some("auto") {
                push(out, Setter::ZIndex(None));
            } else if let Some(n) = single_number(&toks) {
                // a `calc()` integer rounds to the nearest (CSS Values 4)
                push(out, Setter::ZIndex(Some(n.round() as i32)));
            }
        }
        // ADR-0054. `container-name` is modelled as a single name (a
        // space-separated list of names is a rare v1 gap, see the ADR).
        "container-type" => single_ident(&toks)
            .and_then(|s| parse_container_type(&s))
            .map(|v| push(out, Setter::ContainerType(v)))
            .unwrap_or(()),
        "container-name" => {
            let s = ValueParser::new(&toks).rest_as_string();
            push(
                out,
                Setter::ContainerName(if s.is_empty() || s == ident::NONE {
                    None
                } else {
                    Some(s)
                }),
            );
        }
        "container" => {
            // shorthand: `container: <name>? / <type>` (name optional)
            let s = ValueParser::new(&toks).rest_as_string();
            let (name_part, type_part) = match s.split_once('/') {
                Some((n, t)) => (n.trim(), t.trim()),
                None => ("", s.trim()),
            };
            if let Some(t) = parse_container_type(type_part) {
                push(out, Setter::ContainerType(t));
            }
            push(
                out,
                Setter::ContainerName(if name_part.is_empty() || name_part == ident::NONE {
                    None
                } else {
                    Some(name_part.to_string())
                }),
            );
        }

        // ADR-0058, custom title bars.
        "app-region" => single_ident(&toks)
            .and_then(|s| parse_app_region(&s))
            .map(|v| push(out, Setter::AppRegion(v)))
            .unwrap_or(()),

        "flex-direction" => single_ident(&toks)
            .and_then(|s| parse_flex_direction(&s))
            .map(|v| push(out, Setter::FlexDirection(v)))
            .unwrap_or(()),
        "flex-wrap" => single_ident(&toks)
            .and_then(|s| parse_flex_wrap(&s))
            .map(|v| push(out, Setter::FlexWrap(v)))
            .unwrap_or(()),
        "flex-grow" => single_number(&toks)
            .map(|n| push(out, Setter::FlexGrow(n)))
            .unwrap_or(()),
        "flex-shrink" => single_number(&toks)
            .map(|n| push(out, Setter::FlexShrink(n)))
            .unwrap_or(()),
        "flex-basis" => len1(&toks)
            .map(|l| push(out, Setter::FlexBasis(l)))
            .unwrap_or(()),
        "flex" => expand_flex(&toks, out, important),
        "order" => single_number(&toks)
            .map(|n| push(out, Setter::Order(n.round() as i32)))
            .unwrap_or(()),
        "justify-content" => align1(&toks)
            .map(|v| push(out, Setter::JustifyContent(v)))
            .unwrap_or(()),
        "align-items" => align1(&toks)
            .map(|v| push(out, Setter::AlignItems(v)))
            .unwrap_or(()),
        "align-self" => align1(&toks)
            .map(|v| push(out, Setter::AlignSelf(v)))
            .unwrap_or(()),
        "align-content" => align1(&toks)
            .map(|v| push(out, Setter::AlignContent(v)))
            .unwrap_or(()),
        "gap" | "grid-gap" => {
            let ls = parse_two_lengths(&toks);
            if let Some((row, col)) = ls {
                push(out, Setter::RowGap(row));
                push(out, Setter::ColumnGap(col));
            }
        }
        "row-gap" => len1(&toks)
            .map(|l| push(out, Setter::RowGap(l)))
            .unwrap_or(()),
        "column-gap" => len1(&toks)
            .map(|l| push(out, Setter::ColumnGap(l)))
            .unwrap_or(()),

        #[cfg(feature = "grid")]
        "grid-template-columns" => {
            if let Some(v) = parse_track_list(value_src) {
                push(out, Setter::GridTemplateColumns(v));
            }
        }
        #[cfg(feature = "grid")]
        "grid-template-rows" => {
            if let Some(v) = parse_track_list(value_src) {
                push(out, Setter::GridTemplateRows(v));
            }
        }
        #[cfg(feature = "grid")]
        "grid-auto-flow" => {
            if let Some(v) = parse_grid_auto_flow(value_src) {
                push(out, Setter::GridAutoFlow(v));
            }
        }
        #[cfg(feature = "grid")]
        "grid-column" => {
            if let Some(v) = parse_grid_line(value_src) {
                push(out, Setter::GridColumn(v));
            }
        }
        #[cfg(feature = "grid")]
        "grid-row" => {
            if let Some(v) = parse_grid_line(value_src) {
                push(out, Setter::GridRow(v));
            }
        }

        ident::COLOR => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::Color(c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::TEXT)),
            None => {}
        },
        "background-color" => match color_or_current(&toks) {
            Some(Some(c)) => push(out, Setter::BackgroundColor(c)),
            Some(None) => push(out, Setter::CurrentColor(current_color::BACKGROUND)),
            None => {}
        },
        ident::BACKGROUND => {
            // v1: pull out a colour if present; stash the rest raw.
            if let Some(c) = color_anywhere(&toks) {
                push(out, Setter::BackgroundColor(c));
            }
            push(
                out,
                Setter::Raw(ident::BACKGROUND.into(), value_src.trim().to_string()),
            );
        }
        "font" => expand_font(&toks, out, important),
        "font-family" => {
            let fam = ValueParser::new(&toks).rest_as_string();
            if !fam.is_empty() {
                push(out, Setter::FontFamily(fam));
            }
        }
        "font-size" => {
            if let Some(l) = parse_font_size(&toks) {
                push(out, Setter::FontSize(l));
            }
        }
        "font-weight" => {
            if let Some(w) = parse_font_weight(&toks) {
                push(out, Setter::FontWeight(w));
            }
        }
        "font-style" => match global.as_deref() {
            Some("italic") => push(out, Setter::FontStyleP(FontStyle::Italic)),
            Some("oblique") => push(out, Setter::FontStyleP(FontStyle::Oblique)),
            Some("normal") => push(out, Setter::FontStyleP(FontStyle::Normal)),
            _ => {}
        },
        "line-height" => {
            if let Some(lh) = parse_line_height(&toks) {
                push(out, Setter::LineHeightP(lh));
            }
        }
        #[cfg(feature = "rtl")]
        "direction" => match single_ident(&toks).as_deref() {
            Some("ltr") => push(out, Setter::Direction(Direction::Ltr)),
            Some(ident::RTL) => push(out, Setter::Direction(Direction::Rtl)),
            _ => {}
        },
        #[cfg(feature = "rtl")]
        "unicode-bidi" => {
            let v = match single_ident(&toks).as_deref() {
                Some("normal") => Some(UnicodeBidi::Normal),
                Some(ident::EMBED) => Some(UnicodeBidi::Embed),
                Some("isolate") => Some(UnicodeBidi::Isolate),
                Some("bidi-override") => Some(UnicodeBidi::BidiOverride),
                Some("isolate-override") => Some(UnicodeBidi::IsolateOverride),
                Some("plaintext") => Some(UnicodeBidi::Plaintext),
                _ => None,
            };
            if let Some(v) = v {
                push(out, Setter::UnicodeBidi(v));
            }
        }
        // the logical box properties (ADR-0202)
        "margin-inline"
        | "margin-inline-start"
        | "margin-inline-end"
        | "margin-block"
        | "margin-block-start"
        | "margin-block-end"
        | "padding-inline"
        | "padding-inline-start"
        | "padding-inline-end"
        | "padding-block"
        | "padding-block-start"
        | "padding-block-end"
        | "inset-inline"
        | "inset-inline-start"
        | "inset-inline-end"
        | "inset-block"
        | "inset-block-start"
        | "inset-block-end"
        | "border-inline"
        | "border-inline-start"
        | "border-inline-end"
        | "border-inline-width"
        | "border-inline-style"
        | "border-inline-color"
        | "border-inline-start-width"
        | "border-inline-start-style"
        | "border-inline-start-color"
        | "border-inline-end-width"
        | "border-inline-end-style"
        | "border-inline-end-color"
        | "border-block"
        | "border-block-start"
        | "border-block-end"
        | "border-block-width"
        | "border-block-style"
        | "border-block-color"
        | "border-block-start-width"
        | "border-block-start-style"
        | "border-block-start-color"
        | "border-block-end-width"
        | "border-block-end-style"
        | "border-block-end-color" => logical_box(&name_l, &toks, important, out),
        "text-align" => single_ident(&toks)
            .and_then(|s| parse_text_align(&s))
            .map(|v| push(out, Setter::TextAlign(v)))
            .unwrap_or(()),
        "white-space" => single_ident(&toks)
            .and_then(|s| parse_white_space(&s))
            .map(|v| push(out, Setter::WhiteSpace(v)))
            .unwrap_or(()),
        "letter-spacing" => {
            if global.as_deref() == Some("normal") {
                push(out, Setter::LetterSpacing(LengthValue::Dip(0.0)));
            } else if let Some(l) = len1(&toks) {
                push(out, Setter::LetterSpacing(l));
            }
        }
        "vertical-align" => {
            if let Some(v) = parse_vertical_align(&toks) {
                push(out, Setter::VerticalAlign(v));
            }
        }
        "text-indent" => {
            // v1: ignore the optional `hanging` / `each-line` keywords
            if let Some(l) = len1(&toks) {
                push(out, Setter::TextIndent(l));
            }
        }

        "opacity" => single_number_or_percent(&toks)
            .map(|n| push(out, Setter::Opacity(n.clamp(0.0, 1.0))))
            .unwrap_or(()),
        "visibility" => match global.as_deref() {
            Some("visible") => push(out, Setter::Visibility(Visibility::Visible)),
            Some(ident::HIDDEN) => push(out, Setter::Visibility(Visibility::Hidden)),
            Some("collapse") => push(out, Setter::Visibility(Visibility::Collapse)),
            _ => {}
        },
        // (`inherit` and the other CSS-wide keywords are handled above,
        // ADR-0123)
        "pointer-events" => match global.as_deref() {
            Some(ident::NONE) => push(out, Setter::PointerEvents(PointerEvents::None)),
            None => {}
            Some(_) => push(out, Setter::PointerEvents(PointerEvents::Auto)),
        },
        "cursor" => {
            let s = ValueParser::new(&toks).rest_as_string();
            push(
                out,
                Setter::Cursor(if s.is_empty() || s == "auto" {
                    None
                } else {
                    Some(s)
                }),
            );
        }
        // `behavior: <name>...` (ADR-0031). `none` / empty clears. Names are
        // lowercased idents; the engine looks each up in its behavior registry.
        "behavior" => {
            let names = idents(&toks);
            let list: SmallVec<[Yarn; 1]> = if names.iter().any(|n| n == ident::NONE) {
                SmallVec::new()
            } else {
                names.into_iter().map(Yarn::from_string).collect()
            };
            push(out, Setter::Behavior(list));
        }

        // `material: none | <name>...` (ADR-0271): lowercased idents, in the
        // page's order; the host knows which are its own (ADR-0270)
        ident::MATERIAL => {
            let names = idents(&toks);
            let list = (!names.is_empty() && !names.iter().any(|n| n == ident::NONE))
                .then(|| names.join(" ").into());
            push(out, Setter::Material(list));
        }

        // scrollbars ---------------------------------------------------------
        // `scrollbar-width`: `auto` (6px) | `thin` (4px) | `none` (0) | <length>
        "scrollbar-width" => match global.as_deref() {
            Some("auto") => push(out, Setter::ScrollbarWidth(LengthValue::Dip(6.0))),
            Some("thin") => push(out, Setter::ScrollbarWidth(LengthValue::Dip(4.0))),
            Some(ident::NONE) => push(out, Setter::ScrollbarWidth(LengthValue::Dip(0.0))),
            _ => {
                if let Some(l) = len1(&toks) {
                    push(out, Setter::ScrollbarWidth(l));
                }
            }
        },
        // `scrollbar-color`: `<thumb> [<track>]` | `auto` (keep initial)
        "scrollbar-color" => {
            if global.as_deref() != Some("auto") {
                let mut p = ValueParser::new(&toks);
                if let Some(thumb) = p.try_color() {
                    let track = p.try_color().unwrap_or(rwg_value::Color::TRANSPARENT);
                    push(out, Setter::ScrollbarColor(thumb, track));
                }
            }
        }
        // logical `scrollbar-margin: <ends> [<inner> [<outer>]]`.
        // `<ends>` = `auto` -> match the frame's border-radius.
        "scrollbar-margin" => {
            let mut p = ValueParser::new(&toks);
            match p.try_length() {
                Some(LengthValue::Auto) => push(out, Setter::ScrollbarMarginEnds(None)),
                Some(l) => push(out, Setter::ScrollbarMarginEnds(Some(l))),
                None => {}
            }
            if let Some(inner) = p.try_length() {
                push(out, Setter::ScrollbarMarginInner(inner));
                if let Some(outer) = p.try_length() {
                    push(out, Setter::ScrollbarMarginOuter(outer));
                }
            }
        }
        // `scroll-behavior: auto | smooth` (ADR-0101)
        "scroll-behavior" => match global.as_deref() {
            Some("auto") => push(out, Setter::ScrollBehaviorSmooth(false)),
            Some("smooth") => push(out, Setter::ScrollBehaviorSmooth(true)),
            _ => {}
        },

        // animations (ADR-0097): the shorthand sets every longhand list
        "animation" => {
            if let Some(a) = crate::animation::parse_shorthand(value_src) {
                push(out, Setter::AnimationName(a.name));
                push(out, Setter::AnimationDuration(a.duration));
                push(out, Setter::AnimationTimingFunction(a.timing));
                push(out, Setter::AnimationDelay(a.delay));
                push(out, Setter::AnimationIterationCount(a.iteration_count));
                push(out, Setter::AnimationDirection(a.direction));
                push(out, Setter::AnimationFillMode(a.fill_mode));
                push(out, Setter::AnimationPlayState(a.paused));
            }
        }
        "animation-name" => {
            if let Some(v) = crate::animation::parse_name_list(value_src) {
                push(out, Setter::AnimationName(v));
            }
        }
        "animation-duration" => {
            if let Some(v) = crate::animation::parse_time_list(value_src, false) {
                push(out, Setter::AnimationDuration(v));
            }
        }
        "animation-timing-function" => {
            if let Some(v) = crate::transition::parse_easing_list(value_src) {
                push(out, Setter::AnimationTimingFunction(v));
            }
        }
        "animation-delay" => {
            if let Some(v) = crate::animation::parse_time_list(value_src, true) {
                push(out, Setter::AnimationDelay(v));
            }
        }
        "animation-iteration-count" => {
            if let Some(v) = crate::animation::parse_iteration_list(value_src) {
                push(out, Setter::AnimationIterationCount(v));
            }
        }
        "animation-direction" => {
            if let Some(v) = crate::animation::parse_direction_list(value_src) {
                push(out, Setter::AnimationDirection(v));
            }
        }
        "animation-fill-mode" => {
            if let Some(v) = crate::animation::parse_fill_list(value_src) {
                push(out, Setter::AnimationFillMode(v));
            }
        }
        "animation-play-state" => {
            if let Some(v) = crate::animation::parse_play_state_list(value_src) {
                push(out, Setter::AnimationPlayState(v));
            }
        }

        // transitions (ADR-0093): the shorthand sets every longhand list
        "transition" => {
            if let Some(t) = crate::transition::parse_shorthand(value_src) {
                push(out, Setter::TransitionProperty(t.property));
                push(out, Setter::TransitionDuration(t.duration));
                push(out, Setter::TransitionDelay(t.delay));
                push(out, Setter::TransitionTimingFunction(t.timing));
                push(out, Setter::TransitionBehavior(t.allow_discrete));
            }
        }
        "transition-property" => {
            if let Some(v) = crate::transition::parse_property_list(value_src) {
                push(out, Setter::TransitionProperty(v));
            }
        }
        "transition-duration" => {
            if let Some(v) = crate::transition::parse_time_list(value_src, false) {
                push(out, Setter::TransitionDuration(v));
            }
        }
        "transition-delay" => {
            if let Some(v) = crate::transition::parse_time_list(value_src, true) {
                push(out, Setter::TransitionDelay(v));
            }
        }
        "transition-timing-function" => {
            if let Some(v) = crate::transition::parse_easing_list(value_src) {
                push(out, Setter::TransitionTimingFunction(v));
            }
        }
        "transition-behavior" => {
            if let Some(v) = crate::transition::parse_behavior_list(value_src) {
                push(out, Setter::TransitionBehavior(v));
            }
        }

        // `scrollbar-thumb-margin: <block> [<inline>]` - insets the thumb inside its track.
        "scrollbar-gutter" => {
            if let Some(g) = parse_scrollbar_gutter(&idents(&toks)) {
                push(out, Setter::ScrollbarGutter(g));
            }
        }
        "text-overflow" => {
            let mut p = ValueParser::new(&toks);
            let value = if p.try_keyword("clip") {
                TextOverflow::Clip
            } else if p.try_keyword("ellipsis") {
                TextOverflow::Ellipsis
            } else {
                return;
            };
            if p.at_end() {
                push(out, Setter::TextOverflow(value));
            }
        }
        "text-transform" => match idents(&toks).as_slice() {
            [k] if k == ident::NONE => push(out, Setter::TextTransform(TextTransform::None)),
            [k] if k == "uppercase" => push(out, Setter::TextTransform(TextTransform::Uppercase)),
            [k] if k == "lowercase" => push(out, Setter::TextTransform(TextTransform::Lowercase)),
            [k] if k == "capitalize" => push(out, Setter::TextTransform(TextTransform::Capitalize)),
            _ => {}
        },
        "interpolate-size" => match idents(&toks).as_slice() {
            [k] if k == "allow-keywords" => push(out, Setter::InterpolateSize(true)),
            [k] if k == "numeric-only" => push(out, Setter::InterpolateSize(false)),
            _ => {}
        },
        // `word-wrap` is the legacy name (ADR-0147)
        "overflow-wrap" | "word-wrap" => {
            let v = match idents(&toks).as_slice() {
                [k] if k == "normal" => Some(OverflowWrap::Normal),
                [k] if k == "break-word" => Some(OverflowWrap::BreakWord),
                [k] if k == "anywhere" => Some(OverflowWrap::Anywhere),
                _ => None,
            };
            if let Some(v) = v {
                push(out, Setter::OverflowWrap(v));
            }
        }
        "tab-key" => match idents(&toks).as_slice() {
            [k] if k == ident::FOCUS => push(out, Setter::TabKey(TabKey::Focus)),
            [k] if k == "insert" => push(out, Setter::TabKey(TabKey::Insert)),
            [k] if k == "spaces" => push(out, Setter::TabKey(TabKey::Spaces)),
            _ => {}
        },
        "tab-size" => {
            if let Some(n) = single_number(&toks) {
                if n >= 0.0 {
                    push(out, Setter::TabSpaces(n));
                }
            } else if let Some(l) = len1(&toks) {
                push(out, Setter::TabLength(l));
            }
        }
        "word-break" => {
            let v = match idents(&toks).as_slice() {
                [k] if k == "normal" => Some(WordBreak::Normal),
                [k] if k == "break-all" => Some(WordBreak::BreakAll),
                [k] if k == "keep-all" => Some(WordBreak::KeepAll),
                [k] if k == "break-word" => Some(WordBreak::BreakWord),
                _ => None,
            };
            if let Some(v) = v {
                push(out, Setter::WordBreak(v));
            }
        }
        "caret-color" => match idents(&toks).as_slice() {
            [k] if k == "auto" => push(out, Setter::CaretColor(None)),
            _ => {
                if let Some(c) = color_or_current(&toks) {
                    push(out, Setter::CaretColor(c));
                }
            }
        },
        "caret-shape" => {
            let shape = match idents(&toks).as_slice() {
                [k] if k == "auto" => Some(CaretShape::Auto),
                [k] if k == ident::BAR => Some(CaretShape::Bar),
                [k] if k == "block" => Some(CaretShape::Block),
                [k] if k == "underscore" => Some(CaretShape::Underscore),
                _ => None,
            };
            if let Some(s) = shape {
                push(out, Setter::CaretShape(s));
            }
        }
        "caret-animation" => match idents(&toks).as_slice() {
            [k] if k == "auto" => push(out, Setter::CaretAnimation(CaretAnimation::Auto)),
            [k] if k == "manual" => push(out, Setter::CaretAnimation(CaretAnimation::Manual)),
            _ => {}
        },
        "caret-foreground" => match idents(&toks).as_slice() {
            [k] if k == "auto" => push(out, Setter::CaretForeground(None)),
            _ => {
                if let Some(Some(c)) = color_or_current(&toks) {
                    push(out, Setter::CaretForeground(Some(c)));
                }
            }
        },
        "caret-blink-time" => match idents(&toks).as_slice() {
            [k] if k == "auto" => push(out, Setter::CaretBlinkTime(None)),
            _ => {
                if let Some([ms]) = crate::transition::parse_time_list(value_src, false).as_deref()
                {
                    push(out, Setter::CaretBlinkTime(Some(*ms)));
                }
            }
        },
        "scrollbar-drag" => {
            let mut p = ValueParser::new(&toks);
            let mode = if p.try_keyword("live") {
                ScrollbarDrag::Live
            } else if p.try_keyword("deferred") {
                ScrollbarDrag::Deferred
            } else {
                return;
            };
            if p.at_end() {
                push(out, Setter::ScrollbarDrag(mode));
            }
        }
        "scrollbar-reveal" => {
            let r = match idents(&toks).as_slice() {
                [k] if k == "edge" => Some(ScrollbarReveal::Edge),
                [k] if k == ident::HOVER => Some(ScrollbarReveal::Hover),
                [k] if k == ident::SCROLL => Some(ScrollbarReveal::Scroll),
                [k] if k == "always" => Some(ScrollbarReveal::Always),
                _ => None,
            };
            if let Some(r) = r {
                push(out, Setter::ScrollbarReveal(r));
            }
        }
        "scrollbar-thumb-margin" => {
            let mut p = ValueParser::new(&toks);
            if let Some(block) = p.try_length() {
                let inline = p.try_length().unwrap_or(block);
                push(out, Setter::ScrollbarThumbMargin(block, inline));
            }
        }

        // deferred to later modules - keep the raw text
        ident::BOX_SHADOW
        | "text-shadow"
        | ident::BACKGROUND_IMAGE
        | "background-position"
        | "background-size"
        | "background-repeat"
        | ident::TRANSFORM
        | ident::TRANSFORM_ORIGIN
        | "filter"
        | "backdrop-filter"
        | ident::TEXT_DECORATION
        | ident::TEXT_DECORATION_LINE
        | "object-fit"
        | "user-select"
        | ident::CONTENT
        | "clip-path"
        | "aspect-ratio"
        | "will-change" => {
            push(
                out,
                Setter::Raw(name_l.clone(), value_src.trim().to_string()),
            );
        }

        _ if is_global => { /* global keyword on unknown prop: ignore */ }
        _ => {
            push(out, Setter::Raw(name_l, value_src.trim().to_string()));
        }
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

impl LengthValue {
    fn resolve_px_absolute(self) -> Option<f32> {
        match self {
            LengthValue::Dip(v) => Some(v),
            _ => None,
        }
    }
}

fn idents(toks: &[Token]) -> Vec<String> {
    toks.iter()
        .filter_map(|t| match t {
            Token::Ident(s) => Some(s.to_string().to_ascii_lowercase()),
            _ => None,
        })
        .collect()
}

/// `auto | stable && both-edges? | predict | overlay` (ADR-0088).
fn parse_scrollbar_gutter(ids: &[String]) -> Option<ScrollbarGutter> {
    let has = |w: &str| ids.iter().any(|i| i.eq_ignore_ascii_case(w));
    match ids.len() {
        1 if has("auto") => Some(ScrollbarGutter::Auto),
        1 if has("stable") => Some(ScrollbarGutter::Stable),
        2 if has("stable") && has("both-edges") => Some(ScrollbarGutter::StableBothEdges),
        1 if has("predict") => Some(ScrollbarGutter::Predict),
        1 if has("overlay") => Some(ScrollbarGutter::Overlay),
        _ => None,
    }
}

fn single_ident(toks: &[Token]) -> Option<String> {
    let v = idents(toks);
    if v.len() == 1 {
        Some(v.into_iter().next().unwrap())
    } else {
        v.into_iter().next()
    }
}

/// A `calc()` / `min()` / `max()` / `clamp()` value as a number (ADR-0079):
/// `Some(result)` when `toks` starts with one - `None` inside meaning it
/// isn't a number - and `None` when it doesn't start with one.
fn math_number(toks: &[Token], percent: bool) -> Option<Option<f32>> {
    let i = toks.iter().position(|t| !matches!(t, Token::Whitespace))?;
    match &toks[i] {
        Token::Function(f) if crate::calc::is_math_function(f) => {
            Some(crate::calc::number(toks, i, percent))
        }
        _ => None,
    }
}

fn single_number(toks: &[Token]) -> Option<f32> {
    if let Some(v) = math_number(toks, false) {
        return v;
    }
    toks.iter().find_map(|t| match t {
        Token::Number { value, .. } => Some(*value as f32),
        _ => None,
    })
}

fn single_number_or_percent(toks: &[Token]) -> Option<f32> {
    if let Some(v) = math_number(toks, true) {
        return v;
    }
    toks.iter().find_map(|t| match t {
        Token::Number { value, .. } => Some(*value as f32),
        Token::Percentage(p) => Some(*p as f32 / 100.0),
        _ => None,
    })
}

/// A logical box property (ADR-0202): `margin-inline-start`,
/// `padding-block`, `border-inline-end-color`, .... The block axis is
/// vertical (horizontal writing only), so its edges are `top` / `bottom`
/// at once; an inline edge becomes a [`Setter::Inline`], whose side the
/// cascade picks by the element's `direction`. A two-edge form takes one
/// or two lengths (start, end); a border shorthand, style or colour one
/// value for both.
fn logical_box(name: &str, toks: &[Token], important: bool, out: &mut Vec<LonghandDecl>) {
    let Some((group, rest)) = name.split_once('-') else {
        return;
    };
    let (inline, rest) = match rest.split_once('-') {
        Some((axis, rest)) => (axis == ident::INLINE, rest),
        None => (rest == ident::INLINE, ""),
    };
    let (edges, part): (&[usize], &str) = match rest.split_once('-') {
        Some((ident::START, part)) => (&[0], part),
        Some((ident::END, part)) => (&[1], part),
        _ => match rest {
            ident::START => (&[0], ""),
            ident::END => (&[1], ""),
            part => (&[0, 1], part),
        },
    };
    // each edge's physical side: a placeholder for an inline one
    let side = |edge: usize| match (inline, edge) {
        (true, 0) => Side::Left,
        (true, _) => Side::Right,
        (false, 0) => Side::Top,
        (false, _) => Side::Bottom,
    };
    // edge `e`'s value of one or two: the second, if any, is the end's
    let pick = |vals: &[f32], e: usize| -> Option<usize> {
        if vals.is_empty() {
            None
        } else if edges.len() == 2 && e == 1 && vals.len() > 1 {
            Some(1)
        } else {
            Some(0)
        }
    };
    let mut setters: SmallVec<[(usize, Setter); 4]> = SmallVec::new();
    match (group, part) {
        ("margin" | "padding" | "inset", "") => {
            let mut p = ValueParser::new(toks);
            let mut vals: SmallVec<[LengthValue; 2]> = SmallVec::new();
            while vals.len() < 2
                && let Some(l) = p.try_length()
            {
                vals.push(l);
            }
            let marks = vec![0.0; vals.len()];
            for &e in edges {
                let Some(i) = pick(&marks, e) else { return };
                let (s, l) = (side(e), vals[i]);
                setters.push((
                    e,
                    match group {
                        "margin" => Setter::Margin(s, l),
                        "padding" => Setter::Padding(s, l),
                        _ => Setter::Inset(s, l),
                    },
                ));
            }
        }
        ("border", "") => {
            for &e in edges {
                let mut tmp = Vec::new();
                expand_border_shorthand(toks, &mut tmp, important, &[side(e)]);
                setters.extend(tmp.into_iter().map(|d| (e, d.setter)));
            }
        }
        ("border", ident::WIDTH) => {
            let mut p = ValueParser::new(toks);
            let mut vals: SmallVec<[f32; 2]> = SmallVec::new();
            while vals.len() < 2
                && let Some(LengthValue::Dip(v)) = p.try_length()
            {
                vals.push(v);
            }
            for &e in edges {
                let Some(i) = pick(&vals, e) else { return };
                setters.push((e, Setter::BorderWidth(side(e), vals[i])));
            }
        }
        ("border", ident::STYLE) => {
            let Some(v) = parse_border_style_kw(toks) else {
                return;
            };
            for &e in edges {
                setters.push((e, Setter::BorderStyleSide(side(e), v)));
            }
        }
        ("border", ident::COLOR) => {
            let Some(c) = color_or_current(toks) else {
                return;
            };
            for &e in edges {
                setters.push((
                    e,
                    match c {
                        Some(c) => Setter::BorderColorSide(side(e), c),
                        None => Setter::CurrentColor(current_color::border(side(e))),
                    },
                ));
            }
        }
        _ => return,
    }
    for (e, s) in setters {
        let setter = if inline {
            let edge = if e == 0 {
                InlineEdge::Start
            } else {
                InlineEdge::End
            };
            Setter::Inline(edge, Box::new(s))
        } else {
            s
        };
        out.push(LonghandDecl { setter, important });
    }
}

fn len1(toks: &[Token]) -> Option<LengthValue> {
    ValueParser::new(toks).try_length()
}

/// A size: a length, or `min-content` / `max-content` / `fit-content`
/// (ADR-0186).
fn size1(toks: &[Token]) -> Option<LengthValue> {
    ValueParser::new(toks).try_size()
}

/// A `max-width` / `max-height`: [`size1`], or `none` (no limit, `Auto`).
fn max_size1(toks: &[Token]) -> Option<LengthValue> {
    match idents(toks).as_slice() {
        [k] if k == ident::NONE => Some(LengthValue::Auto),
        _ => size1(toks),
    }
}

fn num_px(toks: &[Token]) -> Option<f32> {
    match ValueParser::new(toks).try_length()? {
        LengthValue::Dip(v) => Some(v),
        _ => None,
    }
}

fn color_anywhere(toks: &[Token]) -> Option<rwg_value::Color> {
    let mut p = ValueParser::new(toks);
    loop {
        if let Some(c) = p.try_color() {
            return Some(c);
        }
        p.next()?;
    }
}

fn parse_display(toks: &[Token]) -> Option<Display> {
    let words = idents(toks);
    if words.iter().any(|w| w == ident::NONE) {
        return Some(Display::None);
    }
    if words.iter().any(|w| w == "contents") {
        return Some(Display::Contents);
    }
    // the one-word forms are the common ones: `inline-flex`, `inline-grid`
    if words.iter().any(|w| w == "inline-flex") {
        return Some(Display::InlineFlex);
    }
    if words.iter().any(|w| w == "inline-grid") {
        return Some(Display::InlineGrid);
    }
    let inline = words.iter().any(|w| w == ident::INLINE);
    #[cfg(feature = "table")]
    if words.iter().any(|w| w == ident::TABLE) {
        return Some(if inline {
            Display::InlineTable
        } else {
            Display::Table
        });
    }
    if words.iter().any(|w| w == "flex") {
        return Some(if inline {
            Display::InlineFlex
        } else {
            Display::Flex
        });
    }
    if words.iter().any(|w| w == ident::GRID) {
        return Some(if inline {
            Display::InlineGrid
        } else {
            Display::Grid
        });
    }
    match words.first().map(String::as_str) {
        #[cfg(feature = "table")]
        Some(ident::TABLE) => Some(Display::Table),
        #[cfg(feature = "table")]
        Some("inline-table") => Some(Display::InlineTable),
        #[cfg(feature = "table")]
        Some("table-row-group") => Some(Display::TableRowGroup),
        #[cfg(feature = "table")]
        Some("table-header-group") => Some(Display::TableHeaderGroup),
        #[cfg(feature = "table")]
        Some("table-footer-group") => Some(Display::TableFooterGroup),
        #[cfg(feature = "table")]
        Some("table-row") => Some(Display::TableRow),
        #[cfg(feature = "table")]
        Some("table-cell") => Some(Display::TableCell),
        #[cfg(feature = "table")]
        Some("table-column-group") => Some(Display::TableColumnGroup),
        #[cfg(feature = "table")]
        Some("table-column") => Some(Display::TableColumn),
        #[cfg(feature = "table")]
        Some("table-caption") => Some(Display::TableCaption),
        Some("block") => Some(Display::Block),
        Some("inline-block") => Some(Display::InlineBlock),
        Some(ident::INLINE) => Some(Display::Inline),
        Some("flow-root") => Some(Display::Block),
        _ => None,
    }
}

fn parse_position(toks: &[Token]) -> Option<Position> {
    match single_ident(toks)?.as_str() {
        "static" => Some(Position::Static),
        "relative" => Some(Position::Relative),
        "absolute" => Some(Position::Absolute),
        ident::FIXED => Some(Position::Fixed),
        "sticky" => Some(Position::Sticky),
        _ => None,
    }
}

fn parse_overflow(s: &str) -> Option<Overflow> {
    Some(match s {
        "visible" => Overflow::Visible,
        ident::HIDDEN => Overflow::Hidden,
        ident::SCROLL => Overflow::Scroll,
        "auto" => Overflow::Auto,
        "clip" => Overflow::Clip,
        ident::NONE => Overflow::Clip,
        "hidden-scroll" => Overflow::HiddenScroll,
        "scroll-indicator" => Overflow::ScrollIndicator,
        _ => return None,
    })
}

fn parse_container_type(s: &str) -> Option<ContainerType> {
    Some(match s {
        "normal" => ContainerType::Normal,
        "inline-size" => ContainerType::InlineSize,
        ident::SIZE => ContainerType::Size,
        _ => return None,
    })
}

/// `app-region` (ADR-0058). An unrecognized keyword leaves the declaration
/// dropped (the raw-bag/invalid-declaration convention every other keyword
/// property here already follows), not folded to `none` silently.
fn parse_app_region(s: &str) -> Option<AppRegion> {
    Some(match s {
        ident::NONE => AppRegion::None,
        "drag" => AppRegion::Drag,
        "minimize" => AppRegion::Minimize,
        "maximize" => AppRegion::Maximize,
        ident::CLOSE => AppRegion::Close,
        _ => return None,
    })
}

fn parse_flex_direction(s: &str) -> Option<FlexDirection> {
    Some(match s {
        ident::ROW => FlexDirection::Row,
        "row-reverse" => FlexDirection::RowReverse,
        ident::COLUMN => FlexDirection::Column,
        "column-reverse" => FlexDirection::ColumnReverse,
        _ => return None,
    })
}

fn parse_flex_wrap(s: &str) -> Option<FlexWrap> {
    Some(match s {
        "nowrap" => FlexWrap::NoWrap,
        ident::WRAP => FlexWrap::Wrap,
        "wrap-reverse" => FlexWrap::WrapReverse,
        _ => return None,
    })
}

/// Case-insensitive prefix strip (`"REPEAT("` etc.).
#[cfg(feature = "grid")]
fn strip_ci_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let s = s.trim_start();
    (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}

/// `grid-template-columns` / `-rows`: a space-separated track list. Supports
/// `<length>` / `<percentage>` / `<number>fr` / `auto` / `min-content` /
/// `max-content` / `none`, plus `repeat(<int>, <track>+)` (expanded inline).
/// `minmax()` / `fit-content()` / named lines / `auto-fill` are not modelled.
#[cfg(feature = "grid")]
fn parse_track_list(src: &str) -> Option<Vec<TrackSize>> {
    let src = src.trim();
    if src.is_empty() || src.eq_ignore_ascii_case(ident::NONE) {
        return Some(Vec::new());
    }
    let mut out: Vec<TrackSize> = Vec::new();
    let mut rest = src;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if let Some(after) = strip_ci_prefix(rest, "repeat(") {
            // its own `)`, past any `calc(...)` inside
            let mut depth = 0i32;
            let close = after.char_indices().find_map(|(i, c)| {
                match c {
                    '(' => depth += 1,
                    ')' if depth == 0 => return Some(i),
                    ')' => depth -= 1,
                    _ => {}
                }
                None
            })?;
            let (count_s, tracks_s) = after[..close].split_once(',')?;
            let count: usize = count_s.trim().parse().ok()?;
            if !(1..=1024).contains(&count) {
                return None;
            }
            let sub = parse_track_list(tracks_s)?;
            if sub.is_empty() {
                return None;
            }
            for _ in 0..count {
                out.extend(sub.iter().copied());
            }
            rest = &after[close + 1..];
            continue;
        }
        // a track ends at whitespace outside parentheses: `calc(50% - 1em)`
        // is one track
        let mut depth = 0i32;
        let end = rest
            .char_indices()
            .find(|&(_, c)| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                depth == 0 && c.is_whitespace()
            })
            .map_or(rest.len(), |(i, _)| i);
        out.push(parse_one_track(&rest[..end])?);
        rest = &rest[end..];
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(feature = "grid")]
fn parse_one_track(tok: &str) -> Option<TrackSize> {
    let tl = tok.trim().to_ascii_lowercase();
    match tl.as_str() {
        "auto" => return Some(TrackSize::Auto),
        "min-content" => return Some(TrackSize::MinContent),
        "max-content" => return Some(TrackSize::MaxContent),
        _ => {}
    }
    if let Some(n) = tl.strip_suffix("fr") {
        return n.trim().parse::<f32>().ok().map(TrackSize::Fr);
    }
    if let Some(p) = tl.strip_suffix('%') {
        return p
            .trim()
            .parse::<f32>()
            .ok()
            .map(|v| TrackSize::Len(LengthValue::Percent(v)));
    }
    ValueParser::new(&tokenize(tok.trim()))
        .try_length()
        .map(TrackSize::Len)
}

#[cfg(feature = "grid")]
fn parse_grid_auto_flow(src: &str) -> Option<GridAutoFlow> {
    let (mut column, mut dense) = (false, false);
    for w in src.split_whitespace() {
        match w.to_ascii_lowercase().as_str() {
            ident::ROW => column = false,
            ident::COLUMN => column = true,
            "dense" => dense = true,
            _ => return None,
        }
    }
    Some(match (column, dense) {
        (false, false) => GridAutoFlow::Row,
        (false, true) => GridAutoFlow::RowDense,
        (true, false) => GridAutoFlow::Column,
        (true, true) => GridAutoFlow::ColumnDense,
    })
}

/// `grid-column` / `grid-row`: `<start> [ / <end> ]`, each side `auto`, an
/// integer line, or `span <n>`. Named lines are not modelled.
#[cfg(feature = "grid")]
fn parse_grid_line(src: &str) -> Option<GridLine> {
    let (a, b) = match src.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (src, None),
    };
    Some(GridLine {
        start: parse_grid_placement(a)?,
        end: match b {
            Some(b) => parse_grid_placement(b)?,
            None => GridPlacement::Auto,
        },
    })
}

#[cfg(feature = "grid")]
fn parse_grid_placement(s: &str) -> Option<GridPlacement> {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("auto") {
        return Some(GridPlacement::Auto);
    }
    if let Some(n) = strip_ci_prefix(s, ident::SPAN) {
        return n
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&n| n >= 1)
            .map(GridPlacement::Span);
    }
    s.parse::<i16>()
        .ok()
        .filter(|&n| n != 0)
        .map(GridPlacement::Line)
}

fn align1(toks: &[Token]) -> Option<AlignKind> {
    // handle "space-between" etc. which tokenize as ident-delim-ident
    let joined = idents(toks).join("-");
    Some(match joined.as_str() {
        "auto" => AlignKind::Auto,
        ident::START => AlignKind::Start,
        ident::END => AlignKind::End,
        "flex-start" => AlignKind::FlexStart,
        "flex-end" => AlignKind::FlexEnd,
        "center" => AlignKind::Center,
        "baseline" => AlignKind::Baseline,
        "stretch" => AlignKind::Stretch,
        "normal" => AlignKind::Stretch,
        "space-between" => AlignKind::SpaceBetween,
        "space-around" => AlignKind::SpaceAround,
        "space-evenly" => AlignKind::SpaceEvenly,
        _ => return None,
    })
}

fn parse_border_style(s: &str) -> Option<BorderStyle> {
    Some(match s {
        ident::NONE => BorderStyle::None,
        ident::HIDDEN => BorderStyle::Hidden,
        "solid" => BorderStyle::Solid,
        "dashed" => BorderStyle::Dashed,
        "dotted" => BorderStyle::Dotted,
        "double" => BorderStyle::Double,
        "groove" => BorderStyle::Groove,
        "ridge" => BorderStyle::Ridge,
        "inset" => BorderStyle::Inset,
        "outset" => BorderStyle::Outset,
        _ => return None,
    })
}

fn parse_border_style_kw(toks: &[Token]) -> Option<BorderStyle> {
    parse_border_style(&single_ident(toks)?)
}

/// As [`parse_border_style`], plus `outline-style`'s own `auto` keyword (the
/// initial value - "browser picks a platform-appropriate ring"). This engine
/// has no platform focus-ring style to defer to, so `auto` folds to `Solid`,
/// the least surprising concrete rendering.
fn parse_outline_style(s: &str) -> Option<BorderStyle> {
    if s == "auto" {
        return Some(BorderStyle::Solid);
    }
    parse_border_style(s)
}

fn parse_text_align(s: &str) -> Option<TextAlign> {
    Some(match s {
        ident::START => TextAlign::Start,
        ident::END => TextAlign::End,
        "left" => TextAlign::Left,
        "right" => TextAlign::Right,
        "center" => TextAlign::Center,
        "justify" => TextAlign::Justify,
        _ => return None,
    })
}

fn parse_vertical_align(toks: &[Token]) -> Option<VerticalAlign> {
    if let Some(id) = single_ident(toks) {
        return Some(match id.as_str() {
            "baseline" => VerticalAlign::Baseline,
            ident::SUB => VerticalAlign::Sub,
            "super" => VerticalAlign::Super,
            "text-top" => VerticalAlign::TextTop,
            "text-bottom" => VerticalAlign::TextBottom,
            "middle" => VerticalAlign::Middle,
            "cap-middle" => VerticalAlign::CapMiddle,
            "top" => VerticalAlign::Top,
            "bottom" => VerticalAlign::Bottom,
            _ => return None,
        });
    }
    match ValueParser::new(toks).try_length()? {
        LengthValue::Dip(v) => Some(VerticalAlign::Length(v)),
        LengthValue::Percent(v) => Some(VerticalAlign::Percent(v)),
        _ => None,
    }
}

fn parse_white_space(s: &str) -> Option<WhiteSpace> {
    Some(match s {
        "normal" => WhiteSpace::Normal,
        "nowrap" => WhiteSpace::Nowrap,
        ident::PRE => WhiteSpace::Pre,
        "pre-wrap" => WhiteSpace::PreWrap,
        "pre-line" => WhiteSpace::PreLine,
        _ => return None,
    })
}

fn parse_font_size(toks: &[Token]) -> Option<LengthValue> {
    if let Some(kw) = single_ident(toks) {
        return font_size_keyword(&kw).or_else(|| ValueParser::new(toks).try_length());
    }
    ValueParser::new(toks).try_length()
}

/// `font-size`'s keywords: the absolute sizes in px, `smaller` / `larger`
/// relative to the parent.
fn font_size_keyword(kw: &str) -> Option<LengthValue> {
    Some(match kw {
        "xx-small" => LengthValue::Dip(9.0),
        "x-small" => LengthValue::Dip(10.0),
        ident::SMALL => LengthValue::Dip(13.0),
        "medium" => LengthValue::Dip(16.0),
        "large" => LengthValue::Dip(18.0),
        "x-large" => LengthValue::Dip(24.0),
        "xx-large" => LengthValue::Dip(32.0),
        "smaller" => LengthValue::Em(0.83),
        "larger" => LengthValue::Em(1.2),
        _ => return None,
    })
}

/// The `font` shorthand (ADR-0121):
/// `[ <style> || <weight> || <variant> || <stretch> ]? <size> [ / <line-height> ]? <family>`,
/// or a system font keyword (`caption`, `menu`, ...). Like any shorthand it
/// sets every longhand it covers, the omitted ones to their initial values
/// (`normal`). `font-variant` / `font-stretch` aren't modelled: their
/// keywords are accepted and ignored. Without a size and a family the
/// declaration is invalid and sets nothing.
fn expand_font(toks: &[Token], out: &mut Vec<LonghandDecl>, important: bool) {
    let mut push = |s: Setter| {
        out.push(LonghandDecl {
            setter: s,
            important,
        })
    };
    // the system fonts: Windows' message font (Segoe UI 9pt = 12px)
    if let Some(kw) = single_ident(toks)
        && idents(toks).len() == 1
        && matches!(
            kw.as_str(),
            ident::CAPTION
                | ident::ICON
                | ident::MENU
                | "message-box"
                | "small-caption"
                | "status-bar"
        )
    {
        push(Setter::FontStyleP(FontStyle::Normal));
        push(Setter::FontWeight(400));
        push(Setter::FontSize(LengthValue::Dip(12.0)));
        push(Setter::LineHeightP(LineHeight::Normal));
        push(Setter::FontFamily("system-ui".to_string()));
        return;
    }
    let mut p = ValueParser::new(toks);
    let (mut style, mut weight) = (FontStyle::Normal, 400u16);
    // the optional style / weight / variant / stretch, in any order
    let size = loop {
        p.skip_ws();
        match p.peek() {
            Some(Token::Ident(id)) => {
                let id = id.to_ascii_lowercase();
                if let Some(size) = font_size_keyword(&id) {
                    p.next();
                    break size;
                }
                match id.as_str() {
                    "italic" => style = FontStyle::Italic,
                    "oblique" => style = FontStyle::Oblique,
                    "bold" => weight = 700,
                    "bolder" => weight = 600,
                    "lighter" => weight = 300,
                    // `normal` (any of them), `font-variant` / `font-stretch`
                    "normal"
                    | "small-caps"
                    | "ultra-condensed"
                    | "extra-condensed"
                    | "condensed"
                    | "semi-condensed"
                    | "semi-expanded"
                    | ident::EXPANDED
                    | "extra-expanded"
                    | "ultra-expanded" => {}
                    _ => return, // a family before any size: invalid
                }
                p.next();
            }
            // a unitless number other than 0 is a weight; 0 is a size
            Some(Token::Number { value, .. }) if *value != 0.0 => {
                weight = (*value as f32).clamp(1.0, 1000.0) as u16;
                p.next();
            }
            _ => match p.try_length() {
                Some(size) => break size,
                None => return,
            },
        }
    };
    // `/ <line-height>`
    let mut line_height = LineHeight::Normal;
    p.skip_ws();
    if matches!(p.peek(), Some(Token::Delim('/'))) {
        p.next();
        p.skip_ws();
        line_height = match p.peek() {
            Some(Token::Number { value, .. }) => {
                let n = *value as f32;
                p.next();
                LineHeight::Number(n)
            }
            Some(Token::Ident(id)) if id.eq_ignore_ascii_case("normal") => {
                p.next();
                LineHeight::Normal
            }
            _ => match p.try_length() {
                Some(l) => LineHeight::Length(l),
                None => return,
            },
        };
    }
    let family = p.rest_as_string();
    let family = family.trim();
    if family.is_empty() {
        return;
    }
    push(Setter::FontStyleP(style));
    push(Setter::FontWeight(weight));
    push(Setter::FontSize(size));
    push(Setter::LineHeightP(line_height));
    push(Setter::FontFamily(family.to_string()));
}

fn parse_font_weight(toks: &[Token]) -> Option<u16> {
    if let Some(n) = single_number(toks) {
        return Some(n.clamp(1.0, 1000.0) as u16);
    }
    match single_ident(toks)?.as_str() {
        "normal" => Some(400),
        "bold" => Some(700),
        "lighter" => Some(300),
        "bolder" => Some(600),
        _ => None,
    }
}

fn parse_line_height(toks: &[Token]) -> Option<LineHeight> {
    if let Some(id) = single_ident(toks)
        && id == "normal"
    {
        return Some(LineHeight::Normal);
    }
    // `calc(1.2 * 1.25)` is a factor; `calc(1em + 2px)` a length
    if let Some(Some(n)) = math_number(toks, false) {
        return Some(LineHeight::Number(n));
    }
    match toks.iter().find(|t| !matches!(t, Token::Whitespace)) {
        Some(Token::Number { value, .. }) => Some(LineHeight::Number(*value as f32)),
        _ => ValueParser::new(toks).try_length().map(LineHeight::Length),
    }
}

fn parse_two_lengths(toks: &[Token]) -> Option<(LengthValue, LengthValue)> {
    let mut p = ValueParser::new(toks);
    let a = p.try_length()?;
    let b = p.try_length().unwrap_or(a);
    Some((a, b))
}

/// 1-4 length shorthand -> [top, right, bottom, left]
fn parse_box_lengths(toks: &[Token]) -> Option<[LengthValue; 4]> {
    let mut p = ValueParser::new(toks);
    let mut v = Vec::new();
    while let Some(l) = p.try_length() {
        v.push(l);
        if v.len() == 4 {
            break;
        }
    }
    match v.len() {
        1 => Some([v[0], v[0], v[0], v[0]]),
        2 => Some([v[0], v[1], v[0], v[1]]),
        3 => Some([v[0], v[1], v[2], v[1]]),
        4 => Some([v[0], v[1], v[2], v[3]]),
        _ => None,
    }
}

fn expand_box(
    toks: &[Token],
    out: &mut Vec<LonghandDecl>,
    important: bool,
    make: fn(Side, LengthValue) -> Setter,
) {
    if let Some(q) = parse_box_lengths(toks) {
        for (s, l) in [Side::Top, Side::Right, Side::Bottom, Side::Left]
            .into_iter()
            .zip(q)
        {
            out.push(LonghandDecl {
                setter: make(s, l),
                important,
            });
        }
    }
}

fn parse_side_idents<T>(toks: &[Token], f: fn(&str) -> Option<T>) -> [Option<T>; 4] {
    let words = idents(toks);
    let g = |i: usize| words.get(i).and_then(|w| f(w));
    match words.len() {
        1 => {
            let v = f(&words[0]);
            // can't Clone T generically; re-parse
            [f(&words[0]), f(&words[0]), f(&words[0]), v]
        }
        2 => [f(&words[0]), f(&words[1]), f(&words[0]), f(&words[1])],
        3 => [f(&words[0]), f(&words[1]), f(&words[2]), f(&words[1])],
        _ => [g(0), g(1), g(2), g(3)],
    }
}

/// `border-color`'s 1-4 colours, `currentcolor` among them as `Some(None)`.
fn parse_side_colors(toks: &[Token]) -> [Option<Option<rwg_value::Color>>; 4] {
    let mut p = ValueParser::new(toks);
    let mut v = Vec::new();
    while let Some(c) = next_color_or_current(&mut p) {
        v.push(c);
        if v.len() == 4 {
            break;
        }
    }
    match v.len() {
        1 => [Some(v[0]), Some(v[0]), Some(v[0]), Some(v[0])],
        2 => [Some(v[0]), Some(v[1]), Some(v[0]), Some(v[1])],
        3 => [Some(v[0]), Some(v[1]), Some(v[2]), Some(v[1])],
        4 => [Some(v[0]), Some(v[1]), Some(v[2]), Some(v[3])],
        _ => [None, None, None, None],
    }
}

/// The next `<color>` - `Some(None)` for `currentcolor` (ADR-0116).
fn next_color_or_current(p: &mut ValueParser) -> Option<Option<rwg_value::Color>> {
    if let Some(c) = p.try_color() {
        return Some(Some(c));
    }
    p.try_keyword("currentcolor").then_some(None)
}

/// A whole value that's one `<color>` or `currentcolor`.
fn color_or_current(toks: &[Token]) -> Option<Option<rwg_value::Color>> {
    next_color_or_current(&mut ValueParser::new(toks))
}

fn expand_border_shorthand(
    toks: &[Token],
    out: &mut Vec<LonghandDecl>,
    important: bool,
    sides: &[Side],
) {
    // border: <width> || <style> || <color>
    let mut width = None;
    let mut style = None;
    let mut color = None;
    let mut p = ValueParser::new(toks);
    loop {
        p.skip_ws();
        if p.at_end() {
            break;
        }
        if let Some(l) = p.try_length() {
            if let LengthValue::Dip(v) = l {
                width = Some(v);
            }
            continue;
        }
        if let Some(c) = next_color_or_current(&mut p) {
            color = c;
            continue;
        }
        if let Some(id) = p.try_ident() {
            let low = id.to_ascii_lowercase();
            if let Some(bs) = parse_border_style(&low) {
                style = Some(bs);
                continue;
            }
            match low.as_str() {
                "thin" => width = Some(1.0),
                "medium" => width = Some(3.0),
                "thick" => width = Some(5.0),
                _ => {}
            }
            continue;
        }
        // unknown token, bail
        p.next();
    }
    for &s in sides {
        if let Some(w) = width {
            out.push(LonghandDecl {
                setter: Setter::BorderWidth(s, w),
                important,
            });
        }
        if let Some(st) = style {
            out.push(LonghandDecl {
                setter: Setter::BorderStyleSide(s, st),
                important,
            });
        }
        // an omitted colour is the initial `currentcolor`, as for any
        // longhand a shorthand leaves out (ADR-0116)
        out.push(LonghandDecl {
            setter: match color {
                Some(c) => Setter::BorderColorSide(s, c),
                None => Setter::CurrentColor(current_color::border(s)),
            },
            important,
        });
    }
}

/// `outline: <width> || <style> || <color>` (ADR-0056) - same free-order
/// grammar as `border`'s shorthand, but a single ring, not four sides.
fn expand_outline_shorthand(toks: &[Token], out: &mut Vec<LonghandDecl>, important: bool) {
    let mut width = None;
    let mut style = None;
    let mut color = None;
    let mut p = ValueParser::new(toks);
    loop {
        p.skip_ws();
        if p.at_end() {
            break;
        }
        if let Some(l) = p.try_length() {
            match l {
                LengthValue::Dip(v) => width = Some(v),
                // `try_length` treats a bare `auto` keyword as `LengthValue::Auto`
                // and already consumed it -- in this grammar (`outline-width`
                // never accepts `auto`) the only thing it can mean is
                // `outline-style: auto`, so fold it in here rather than
                // silently dropping it (it would never reach the ident check
                // below, since the token is already gone).
                LengthValue::Auto => style = Some(BorderStyle::Solid),
                _ => {}
            }
            continue;
        }
        if let Some(c) = next_color_or_current(&mut p) {
            color = c;
            continue;
        }
        if let Some(id) = p.try_ident() {
            let low = id.to_ascii_lowercase();
            if let Some(os) = parse_outline_style(&low) {
                style = Some(os);
                continue;
            }
            match low.as_str() {
                "thin" => width = Some(1.0),
                "medium" => width = Some(3.0),
                "thick" => width = Some(5.0),
                _ => {}
            }
            continue;
        }
        p.next();
    }
    if let Some(w) = width {
        out.push(LonghandDecl {
            setter: Setter::OutlineWidth(w),
            important,
        });
    }
    if let Some(st) = style {
        out.push(LonghandDecl {
            setter: Setter::OutlineStyle(st),
            important,
        });
    }
    // omitted: the initial `currentcolor` (ADR-0116)
    out.push(LonghandDecl {
        setter: match color {
            Some(c) => Setter::OutlineColor(c),
            None => Setter::CurrentColor(current_color::OUTLINE),
        },
        important,
    });
}

/// `border-radius`: 1-4 lengths, `%` and relative units kept for the
/// cascade (ADR-0115). The elliptical form's vertical radii (after `/`)
/// are dropped: corners are circles.
fn parse_border_radius(toks: &[Token]) -> Option<[LengthValue; 4]> {
    let mut p = ValueParser::new(toks);
    // at most four lengths: an array, not a Vec (ADR-0128)
    let mut v = [LengthValue::Auto; 4];
    let mut n = 0;
    while n < 4
        && let Some(l) = p.try_length()
    {
        v[n] = l;
        n += 1;
    }
    Some(match n {
        1 => [v[0], v[0], v[0], v[0]],
        2 => [v[0], v[1], v[0], v[1]],
        3 => [v[0], v[1], v[2], v[1]],
        4 => [v[0], v[1], v[2], v[3]],
        _ => return None,
    })
}

fn expand_flex(toks: &[Token], out: &mut Vec<LonghandDecl>, important: bool) {
    let words = idents(toks);
    if words.iter().any(|w| w == ident::NONE) {
        out.push(d(Setter::FlexGrow(0.0), important));
        out.push(d(Setter::FlexShrink(0.0), important));
        out.push(d(Setter::FlexBasis(LengthValue::Auto), important));
        return;
    }
    if words.iter().any(|w| w == "auto")
        && toks
            .iter()
            .all(|t| matches!(t, Token::Ident(_) | Token::Whitespace))
    {
        out.push(d(Setter::FlexGrow(1.0), important));
        out.push(d(Setter::FlexShrink(1.0), important));
        out.push(d(Setter::FlexBasis(LengthValue::Auto), important));
        return;
    }
    let mut p = ValueParser::new(toks);
    let mut nums = Vec::new();
    let mut basis = None;
    loop {
        p.skip_ws();
        if p.at_end() {
            break;
        }
        if let Some(n) = p.try_number() {
            nums.push(n);
            continue;
        }
        if let Some(l) = p.try_length() {
            basis = Some(l);
            continue;
        }
        if p.try_ident().is_some() {
            continue;
        }
        p.next();
    }
    let grow = nums.first().copied().unwrap_or(1.0);
    let shrink = nums.get(1).copied().unwrap_or(1.0);
    out.push(d(Setter::FlexGrow(grow), important));
    out.push(d(Setter::FlexShrink(shrink), important));
    out.push(d(
        Setter::FlexBasis(basis.unwrap_or(LengthValue::Dip(0.0))),
        important,
    ));
}

fn d(setter: Setter, important: bool) -> LonghandDecl {
    LonghandDecl { setter, important }
}
