use super::*;

#[test]
fn imports_use_tokens_and_ignore_nested_or_late_requests() {
    let sheet = Stylesheet::parse(
        "@import URL(\"theme)dark.css\") screen; a {color:red} @import 'late.css'; @media screen { @import 'nested.css'; }",
    );
    assert_eq!(sheet.imports.len(), 1);
    assert_eq!(sheet.imports[0].url, "theme)dark.css");
    assert_eq!(sheet.imports[0].media.as_ref().unwrap().clauses, ["screen"]);
}

#[test]
fn url_resolution_uses_tokens_not_comments_or_plain_strings() {
    let mut urls = Vec::new();
    let sheet = Stylesheet::parse_with_url_resolver(
        "/* url(comment.png) */ a { --pic: URL('a)b.png'); background-image: url(icon.png); content: 'url(text.png)'; } @keyframes k { to { background-image: url(end.png); } }",
        &rwg_diagnostics::Diagnostics::default(),
        |s| {
            urls.push(s.to_string());
            Some(format!("app:///css/{s}"))
        },
    );
    assert_eq!(urls, ["a)b.png", "icon.png", "end.png"]);
    let parsed = format!("{sheet:?}");
    assert!(parsed.contains("app:///css/a)b.png"));
    assert!(parsed.contains("app:///css/icon.png"));
    assert!(parsed.contains("app:///css/end.png"));
    assert!(!parsed.contains("app:///css/text.png"));
}
use crate::properties::Setter;

#[test]
fn parses_simple_sheet() {
    let sheet = Stylesheet::parse(
        "
        /* header */
        h1, h2 { color: #333; margin: 0 }
        .box > p { padding: 4px 8px; font-size: 14px }
        ",
    );
    assert_eq!(sheet.rules.len(), 2);
    assert_eq!(sheet.rules[0].selectors.0.len(), 2);
    assert!(
        sheet.rules[0]
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(_)))
    );
    // margin:0 expands to 4
    assert_eq!(
        sheet.rules[0]
            .decls
            .iter()
            .filter(|d| matches!(d.setter, Setter::Margin(..)))
            .count(),
        4
    );
}

#[test]
fn important_flag() {
    let sheet = Stylesheet::parse("a { color: red !important; width: 10px }");
    let decls = &sheet.rules[0].decls;
    let color = decls
        .iter()
        .find(|d| matches!(d.setter, Setter::Color(_)))
        .unwrap();
    assert!(color.important);
    let width = decls
        .iter()
        .find(|d| matches!(d.setter, Setter::Width(_)))
        .unwrap();
    assert!(!width.important);
}

#[test]
fn media_block_attaches() {
    let sheet =
        Stylesheet::parse("a { color: red } @media (min-width: 600px) { a { color: blue } }");
    assert_eq!(sheet.rules.len(), 2);
    assert!(sheet.rules[0].media.is_none());
    assert_eq!(
        sheet.rules[1].media.as_ref().unwrap().clauses,
        vec!["(min-width: 600px)".to_string()]
    );
}

#[test]
fn inline_style() {
    let d = parse_inline_style("color: green; padding: 2px");
    assert!(d.iter().any(|x| matches!(x.setter, Setter::Color(_))));
    assert_eq!(
        d.iter()
            .filter(|x| matches!(x.setter, Setter::Padding(..)))
            .count(),
        4
    );
}

#[test]
fn bad_selector_drops_rule() {
    let sheet = Stylesheet::parse("!!! { color: red } a { color: blue }");
    assert_eq!(sheet.rules.len(), 1);
}

#[test]
fn bad_selector_is_reported_through_diagnostics() {
    // The dropped rule above isn't just silently gone -- it must be
    // observable through the shared diagnostics sink (Phase 0's own
    // stated goal: CSS must not create one more unobservable logging
    // path).
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let sink = Arc::new(Recording::default());
    let diagnostics = Diagnostics::new(sink.clone());
    let sheet =
        Stylesheet::parse_with_diagnostics("!!! { color: red } a { color: blue }", &diagnostics);
    assert_eq!(sheet.rules.len(), 1);
    let recorded = sink.0.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].target, "css.parser");
    assert!(
        recorded[0].message.contains("!!!"),
        "{:?}",
        recorded[0].message
    );
}

#[test]
fn rule_after_value_with_parens_is_not_swallowed() {
    // regression: a `rgba(...)` in a value must not hide the rule's `}`.
    let sheet = Stylesheet::parse(
        ".card { background-color: #fff; box-shadow: 0 2px 6px 0 rgba(0,0,0,0.10) }
         .btn  { display: inline-block; background-color: #1f883d }
         .btn:hover { background-color: #1a7f37 }",
    );
    assert_eq!(
        sheet.rules.len(),
        3,
        "expected 3 rules, got {}",
        sheet.rules.len()
    );
    // .btn actually carries its declarations
    let btn = &sheet.rules[1];
    assert!(
        btn.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Display(_)))
    );
    assert!(btn.decls.iter().any(|d| matches!(
        d.setter,
        Setter::BackgroundColor(c) if c == rwg_value::Color::rgb(0x1f, 0x88, 0x3d)
    )));
    // .card kept only its own two decls (bg + box-shadow raw)
    assert!(sheet.rules[0].decls.len() <= 3);
}

#[test]
fn at_font_face_captured() {
    let sheet = Stylesheet::parse("@font-face { font-family: 'X'; src: url(x.ttf) } a{color:red}");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(sheet.at_rules.len(), 1);
    assert_eq!(sheet.at_rules[0].0, "font-face");
}

#[test]
fn nested_media_conditions_are_conjunctive() {
    let sheet =
        Stylesheet::parse("@media screen { @media (min-width: 900px) { a { color: red } } }");
    assert_eq!(sheet.rules.len(), 1);
    // each nesting level kept as its own clause -- not concatenated into
    // one combined string (see `MediaQuery`'s doc for why: a combined
    // string can't correctly re-evaluate a `not`/comma-OR that lives
    // inside one of the nested levels).
    assert_eq!(
        sheet.rules[0].media.as_ref().unwrap().clauses,
        vec!["screen".to_string(), "(min-width: 900px)".to_string()]
    );
}

#[test]
fn nested_style_rule_with_explicit_ampersand() {
    let sheet = Stylesheet::parse(".card { &:hover { color: red } }");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".card:hover").unwrap()
    );
}

#[test]
fn nested_style_rule_bare_selector_is_implicit_descendant() {
    let sheet = Stylesheet::parse(".card { .title { color: red } }");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".card .title").unwrap()
    );
}

#[test]
fn declarations_and_nested_rules_interleave_in_any_order() {
    // CSS Nesting allows declarations before *and* after a nested rule
    // in the same block, not just declarations-then-rules. Rules land in
    // `sheet.rules` in the order each one *finishes* parsing -- a nested
    // rule completes (and is pushed) before its enclosing rule's own
    // decls-only rule does, since the latter can't be finalised until
    // the whole block (nested rules included) has been scanned. Cascade
    // ordering doesn't care about this array position, only each rule's
    // own `source_order` field (checked separately below), so these
    // assertions look rules up by selector rather than by index.
    let sheet = Stylesheet::parse(".card { color: red; &:hover { color: blue } font-size: 14px; }");
    assert_eq!(sheet.rules.len(), 2);
    let card_sel = parse_selector_list(".card").unwrap();
    let hover_sel = parse_selector_list(".card:hover").unwrap();
    let card = sheet
        .rules
        .iter()
        .find(|r| r.selectors == card_sel)
        .unwrap();
    let hover = sheet
        .rules
        .iter()
        .find(|r| r.selectors == hover_sel)
        .unwrap();
    assert!(
        card.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(255,0,0)))
    );
    assert!(
        card.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::FontSize(_)))
    );
    assert!(
        hover
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(0,0,255)))
    );
}

#[test]
fn deeply_nested_rules_flatten_into_one_fully_expanded_selector() {
    let sheet = Stylesheet::parse(".card { .actions { button { &:hover { color: red } } } }");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".card .actions button:hover").unwrap()
    );
}

#[test]
fn nesting_source_order_puts_the_parent_before_its_nested_child() {
    let sheet = Stylesheet::parse(".card { color: red; &:hover { color: blue } }");
    assert_eq!(sheet.rules.len(), 2);
    let card_sel = parse_selector_list(".card").unwrap();
    let hover_sel = parse_selector_list(".card:hover").unwrap();
    let card = sheet
        .rules
        .iter()
        .find(|r| r.selectors == card_sel)
        .unwrap();
    let hover = sheet
        .rules
        .iter()
        .find(|r| r.selectors == hover_sel)
        .unwrap();
    assert!(card.source_order < hover.source_order);
}

#[test]
fn unparseable_nested_selector_is_dropped_and_reported() {
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let sink = Arc::new(Recording::default());
    let diagnostics = Diagnostics::new(sink.clone());
    // `!!!` doesn't parse as a selector; the enclosing rule's own
    // declaration must still land, only the nested one is dropped.
    let sheet = Stylesheet::parse_with_diagnostics(
        ".card { color: red; !!! { color: blue } }",
        &diagnostics,
    );
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".card").unwrap()
    );
    let recorded = sink.0.lock().unwrap();
    assert!(
        recorded
            .iter()
            .any(|d| d.target == "css.parser" && d.message.contains("!!!"))
    );
}

#[test]
fn nested_at_rule_inside_a_style_rule_is_skipped_without_corrupting_the_rest() {
    // v1 gap (ADR-0053): a nested @-rule inside a style rule isn't
    // parsed -- it must be skipped cleanly, not swallow the rest of the
    // block or the next top-level rule.
    let sheet = Stylesheet::parse(
        ".card { color: red; @media (min-width: 1px) { color: blue } font-size: 14px } \
         a { color: green }",
    );
    assert_eq!(sheet.rules.len(), 2);
    let card = &sheet.rules[0];
    assert_eq!(card.selectors, parse_selector_list(".card").unwrap());
    assert!(
        card.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(255,0,0)))
    );
    assert!(
        card.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::FontSize(_)))
    );
    assert_eq!(sheet.rules[1].selectors, parse_selector_list("a").unwrap());
}

#[test]
fn nested_semicolon_terminated_at_rule_is_skipped_without_corrupting_the_rest() {
    // skip_at_rule_body's *other* path -- `;`-terminated, not
    // `{...}`-block-terminated (the case above already covers that one).
    let sheet = Stylesheet::parse(".card { color: red; @charset \"utf-8\"; font-size: 14px }");
    assert_eq!(sheet.rules.len(), 1);
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".card").unwrap()
    );
    assert!(
        sheet.rules[0]
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(255,0,0)))
    );
    assert!(
        sheet.rules[0]
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::FontSize(_)))
    );
}

#[test]
fn unterminated_nested_rule_does_not_panic() {
    // consume_balanced_block's "never closed" path, exercised through a
    // *nested* rule specifically (the top-level equivalent is covered by
    // truncated_inputs_do_not_panic, which predates nesting).
    let sheet = Stylesheet::parse(".card { &:hover { color: red");
    assert!(sheet.rules.len() <= 1);
}

#[test]
fn top_level_container_rule_parses_name_condition_and_selector() {
    let sheet =
        Stylesheet::parse("@container sidebar (min-width: 400px) { .title { color: red } }");
    assert_eq!(sheet.rules.len(), 1);
    let cq = sheet.rules[0].container.as_ref().expect("container query");
    assert_eq!(cq.name.as_deref(), Some("sidebar"));
    assert_eq!(cq.condition, "(min-width: 400px)");
    assert_eq!(
        sheet.rules[0].selectors,
        parse_selector_list(".title").unwrap()
    );
}

#[test]
fn anonymous_container_rule_has_no_name() {
    let sheet = Stylesheet::parse("@container (min-width: 400px) { a { color: red } }");
    let cq = sheet.rules[0].container.as_ref().expect("container query");
    assert_eq!(cq.name, None);
    assert_eq!(cq.condition, "(min-width: 400px)");
}

#[test]
fn container_rule_nested_inside_a_style_rule_applies_to_the_enclosing_selector() {
    // the realistic usage pattern (ADR-0054): `@container` scoped right
    // next to the component selector it queries, not floated to the
    // top level the way `@media` conventionally is.
    let sheet = Stylesheet::parse(
        ".card { color: blue; @container (min-width: 400px) { color: red; font-size: 14px } }",
    );
    let card_sel = parse_selector_list(".card").unwrap();
    let base = sheet
        .rules
        .iter()
        .find(|r| r.selectors == card_sel && r.container.is_none())
        .expect("the base .card rule, ungated");
    assert!(
        base.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(0, 0, 255)))
    );

    let gated = sheet
        .rules
        .iter()
        .find(|r| r.selectors == card_sel && r.container.is_some())
        .expect("the @container-gated .card rule");
    assert_eq!(
        gated.container.as_ref().unwrap().condition,
        "(min-width: 400px)"
    );
    assert!(
        gated
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(255, 0, 0)))
    );
    assert!(
        gated
            .decls
            .iter()
            .any(|d| matches!(d.setter, Setter::FontSize(_)))
    );
}

#[test]
fn container_rule_nested_inside_a_style_rule_can_contain_further_nested_selectors() {
    // `.card { @container (...) { &:hover { ... } } }` -- the inner
    // `&:hover` still resolves via the normal nesting machinery
    // (ADR-0053) and the resulting rule still carries the container
    // query, same as a directly-gated declaration would.
    let sheet =
        Stylesheet::parse(".card { @container (min-width: 400px) { &:hover { color: red } } }");
    let hover_sel = parse_selector_list(".card:hover").unwrap();
    let rule = sheet
        .rules
        .iter()
        .find(|r| r.selectors == hover_sel)
        .expect(".card:hover rule");
    assert!(rule.container.is_some());
    assert!(
        rule.decls
            .iter()
            .any(|d| matches!(d.setter, Setter::Color(c) if c == rwg_value::Color::rgb(255, 0, 0)))
    );
}

#[test]
fn starting_style_rules_are_marked_top_level_and_nested() {
    // ADR-0108: the rules inside are ordinary rules, marked; the ones
    // around them aren't
    let sheet = Stylesheet::parse(
        ".a { opacity: 1 }              @starting-style { .a { opacity: 0 } @media (min-width: 1px) { .b { opacity: 0 } } }              .c { color: red; @starting-style { opacity: 0; &:hover { color: blue } } }              .d { opacity: 1 }",
    );
    let marked = |sel: &str| {
        let sel = parse_selector_list(sel).unwrap();
        sheet
            .rules
            .iter()
            .filter(|r| r.selectors == sel)
            .map(|r| r.starting)
            .collect::<std::collections::BTreeSet<bool>>()
            .into_iter()
            .collect::<Vec<bool>>()
    };
    assert_eq!(marked(".a"), [false, true]);
    assert_eq!(marked(".b"), [true]);
    assert_eq!(
        marked(".c"),
        [false, true],
        "the base rule and the nested block"
    );
    assert_eq!(marked(".c:hover"), [true]);
    assert_eq!(marked(".d"), [false]);
    assert!(
        sheet.rules.iter().any(|r| r.starting && r.media.is_some()),
        "@media inside keeps its condition"
    );
}

#[test]
fn import_statement_is_retained_for_the_resource_layer() {
    let sheet = Stylesheet::parse("@import url(theme.css) screen and (min-width: 500px);");
    assert_eq!(sheet.imports.len(), 1);
    assert_eq!(sheet.imports[0].url, "theme.css");
    assert_eq!(
        sheet.imports[0].media.as_ref().unwrap().clauses,
        vec!["screen and (min-width: 500px)".to_string()]
    );
}

#[test]
fn supports_body_is_parsed_inline() {
    let sheet = Stylesheet::parse("@supports (display: grid) { a { color: red } } b{color:blue}");
    assert_eq!(sheet.rules.len(), 2);
    assert!(sheet.rules[0].media.is_none());
    assert!(sheet.at_rules.is_empty());
}

#[test]
fn import_statement_at_rule_is_skipped() {
    let sheet = Stylesheet::parse("@import url(reset.css); a { color: red }");
    assert_eq!(sheet.rules.len(), 1);
    assert!(sheet.at_rules.is_empty());
}

#[test]
fn import_quoted_string_form_without_url() {
    // `@import "..."` / `@import '...'` -- the other valid @import syntax,
    // never exercised alongside the `url(...)` form above.
    let sheet = Stylesheet::parse("@import \"reset.css\";");
    assert_eq!(sheet.imports.len(), 1);
    assert_eq!(sheet.imports[0].url, "reset.css");
    assert!(sheet.imports[0].media.is_none());

    let sheet = Stylesheet::parse("@import 'reset.css';");
    assert_eq!(sheet.imports[0].url, "reset.css");
}

#[test]
fn import_url_without_a_trailing_media_query_has_no_media() {
    let sheet = Stylesheet::parse("@import url(reset.css);");
    assert_eq!(sheet.imports.len(), 1);
    assert!(sheet.imports[0].media.is_none());
}

#[test]
fn import_malformed_preludes_are_silently_dropped_not_panicking() {
    // neither `url(...)` nor a quoted string, an empty url, and an
    // unterminated quote must all just not produce an ImportRule --
    // never panic, never guess.
    assert!(Stylesheet::parse("@import screen;").imports.is_empty());
    assert!(Stylesheet::parse("@import url();").imports.is_empty());
    assert!(
        Stylesheet::parse("@import url(unterminated;")
            .imports
            .is_empty()
    );
    assert!(
        Stylesheet::parse("@import \"unterminated;")
            .imports
            .is_empty()
    );
}

#[test]
fn keyframes_block_captured_verbatim() {
    let sheet = Stylesheet::parse("@keyframes spin { from { transform: rotate(0) } to { x: 1 } }");
    assert_eq!(sheet.at_rules.len(), 1);
    assert_eq!(sheet.at_rules[0].0, "keyframes");
    assert_eq!(sheet.at_rules[0].1, "spin");
    assert!(sheet.at_rules[0].2.contains("rotate"));
}

#[test]
fn truncated_inputs_do_not_panic() {
    assert!(Stylesheet::parse("a { color: red").rules.len() <= 1);
    assert!(Stylesheet::parse("a {").rules.is_empty());
    assert!(Stylesheet::parse("@media (x)").rules.is_empty());
    assert!(Stylesheet::parse("a { color").rules.is_empty()); // no colon -> dropped
    assert!(Stylesheet::parse("").rules.is_empty());
}

#[test]
fn malformed_declarations_are_dropped() {
    // no colon, empty value, and a leading `;` are all tolerated
    let d = parse_inline_style("; color ; : red ; width: 5px ;");
    assert_eq!(d.len(), 1);
    assert!(matches!(d[0].setter, Setter::Width(_)));
}

#[test]
fn important_tolerates_spacing() {
    let d = parse_inline_style("color: red  !  important");
    assert!(d[0].important);
    let d = parse_inline_style("color: red ! notimportant");
    assert!(!d[0].important);
}

#[test]
fn cdo_cdc_between_rules_ignored() {
    let sheet = Stylesheet::parse("<!-- a { color: red } --> b { color: blue }");
    assert_eq!(sheet.rules.len(), 2);
}

#[test]
fn stray_rbrace_before_prelude_is_skipped() {
    // a `}` where a selector is expected aborts just that (empty) rule
    let sheet = Stylesheet::parse("} p { color: red } } a { color: blue }");
    assert_eq!(sheet.rules.len(), 2);
    assert_eq!(sheet.rules[0].selectors.0.len(), 1);
}

#[test]
fn unquoted_url_in_at_rule_body_round_trips() {
    // exercises the `Token::Url` arm of push_token_text via a verbatim body
    let sheet = Stylesheet::parse("@font-face { src: url(fonts/x.woff2) format('woff2') }");
    assert_eq!(sheet.at_rules.len(), 1);
    assert!(sheet.at_rules[0].2.contains("url(fonts/x.woff2)"));
}

#[test]
fn tokens_to_string_serialises_token_kinds() {
    // exercise push_token_text via a raw-bag value round-trip
    let d = parse_inline_style("transform: repeat(2, [line] 1fr) 50% ;");
    match &d[0].setter {
        Setter::Raw(k, v) => {
            assert_eq!(k, "transform");
            assert!(v.contains("repeat("));
            assert!(v.contains("[line]"));
            assert!(v.contains('%'));
        }
        other => panic!("expected raw, got {other:?}"),
    }
}
