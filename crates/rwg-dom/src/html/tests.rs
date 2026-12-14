use super::*;
use crate::tree::NodeKind;

fn names(dom: &Dom, id: NodeId) -> Vec<String> {
    dom.descendants(id)
        .into_iter()
        .filter_map(|n| dom.node(n).as_element().map(|e| e.name.to_string()))
        .collect()
}

#[test]
fn basic_document() {
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<!doctype html><html><head><title>T</title></head><body><p>Hello <b>world</b></p></body></html>",
    );
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "Hello world");
    assert!(names(&d, doc).contains(&"title".to_string()));
}

#[test]
fn implied_end_tags() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<ul><li>a<li>b<li>c</ul>");
    let body = body_of(&d, doc);
    let ul = d.child_elements(body).next().unwrap();
    assert_eq!(d.child_elements(ul).count(), 3);
}

#[test]
fn p_auto_closed_by_div() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<p>one<div>two</div>");
    let body = body_of(&d, doc);
    let kids: Vec<_> = d
        .child_elements(body)
        .map(|c| d.node(c).as_element().unwrap().name.clone())
        .collect();
    assert_eq!(kids, vec!["p", "div"]); // div is a sibling of p, not a child
}

#[test]
fn raw_text_script_style() {
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<style>a { color: red } /* < not a tag > */</style><script>if (a<b) {}</script>",
    );
    let all = d.descendants(doc);
    let style = all
        .iter()
        .find(|&&n| d.node(n).as_element().is_some_and(|e| e.name == "style"))
        .unwrap();
    assert!(d.text_content(*style).contains("color: red"));
    let script = all
        .iter()
        .find(|&&n| d.node(n).as_element().is_some_and(|e| e.name == "script"))
        .unwrap();
    assert!(d.text_content(*script).contains("a<b"));
}

#[test]
fn void_elements_and_attrs() {
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        r#"<div class="a b"><img src="x.png" alt=hi><br>tail</div>"#,
    );
    let body = body_of(&d, doc);
    let div = d.child_elements(body).next().unwrap();
    assert_eq!(d.child_elements(div).count(), 2); // img, br  (br is void)
    let img = d.child_elements(div).next().unwrap();
    assert_eq!(d.get_attribute(img, "src"), Some("x.png"));
    assert_eq!(d.get_attribute(img, "alt"), Some("hi"));
    assert_eq!(d.text_content(div), "tail");
}

#[test]
fn entities_decoded() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<p>a &amp; b &lt;c&gt; &#65; &#x42; &nbsp;end</p>");
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "a & b <c> A B \u{00A0}end");
}

/// ADR-0126: a `;` is looked for within an entity's 32 bytes only -
/// a long run of `&` without one stays literal and linear; an entity
/// right after such a run still decodes.
#[test]
fn entities_with_a_bounded_lookahead() {
    assert_eq!(decode_entities("a&b&c"), "a&b&c");
    let run = "&x".repeat(50_000);
    assert_eq!(decode_entities(&format!("{run}&amp;")), format!("{run}&"));
    let long = format!("&{};", "a".repeat(40));
    assert_eq!(decode_entities(&long), long, "longer than any entity");
    assert_eq!(decode_entities("&#x1F600;&#65;"), "\u{1F600}A");
    assert_eq!(
        decode_entities("&#xD800;"),
        "&#xD800;",
        "a surrogate isn't a char"
    );
}

#[test]
fn mismatched_tags_are_tolerated() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<b><i>bold italic</b> still</i> end");
    let body = body_of(&d, doc);
    // no panic; text preserved
    assert_eq!(d.text_content(body), "bold italic still end");
}

#[test]
fn fragment_parse() {
    let mut d = Dom::new();
    let frag = parse_fragment(&mut d, "<span>x</span><span>y</span>", Some("div"));
    assert_eq!(d.child_elements(frag).count(), 2);
    assert!(matches!(d.node(frag).kind, NodeKind::Fragment));
}

#[test]
fn comments_and_doctype_are_skipped() {
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<!DOCTYPE html><!-- a comment --><p>x<!-- inline -->y</p><!-- trailing",
    );
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "xy");
    // no Comment node leaked into the element tree text
    assert!(!names(&d, doc).is_empty());
}

#[test]
fn attribute_value_forms() {
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<input disabled type='radio' name=grp data-x=\"a b\" checked>",
    );
    let body = body_of(&d, doc);
    let inp = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(inp, "disabled"), Some("")); // valueless
    assert_eq!(d.get_attribute(inp, "type"), Some("radio")); // single-quoted
    assert_eq!(d.get_attribute(inp, "name"), Some("grp")); // unquoted
    assert_eq!(d.get_attribute(inp, "data-x"), Some("a b")); // double-quoted w/ space
    assert_eq!(d.get_attribute(inp, "checked"), Some(""));
}

#[test]
fn sciter_shorthand_attrs_attached_to_the_tag_name() {
    // `<input|checkbox(xxx)>` == `<input type="checkbox" name="xxx">`
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<input|checkbox(xxx)>");
    let body = body_of(&d, doc);
    let inp = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(inp, "type"), Some("checkbox"));
    assert_eq!(d.get_attribute(inp, "name"), Some("xxx"));
}

#[test]
fn shorthand_id_and_classes_attached_to_the_tag_name() {
    // `<div#bar.foo.baz>`, the form the site documents
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<div#bar.foo.baz>x</div>");
    let body = body_of(&d, doc);
    let div = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(div, "id"), Some("bar"));
    assert_eq!(d.get_attribute(div, "class"), Some("foo baz"));
}

#[test]
fn sciter_shorthand_attrs_as_separate_space_delimited_tokens() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<div .foo #bar>x</div>");
    let body = body_of(&d, doc);
    let div = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(div, "class"), Some("foo"));
    assert_eq!(d.get_attribute(div, "id"), Some("bar"));
}

#[test]
fn sciter_dot_class_shorthand_repeats_and_merges_with_a_literal_class_attr() {
    // `.name` is repeatable (unlike `#`/`|`/`(`/`^`, which each set a
    // single-valued attribute) since real HTML `class` is itself a
    // space-separated set -- and must combine with an ordinary
    // `class="..."` attribute elsewhere on the same tag, not replace it.
    let mut d = Dom::new();
    let doc = parse_document(&mut d, r#"<div class="a" .b .c>x</div>"#);
    let body = body_of(&d, doc);
    let div = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(div, "class"), Some("a b c"));
}

#[test]
fn sciter_caret_key_shorthand_sets_the_rwg_specific_key_attribute() {
    // `^name` isn't real Sciter syntax -- an rwg-specific addition for
    // the reactor's keyed-list reconciliation (ADR-0035/-0037).
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<li ^row-3>x</li>");
    let body = body_of(&d, doc);
    let li = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(li, "key"), Some("row-3"));
}

#[test]
fn sciter_shorthand_and_a_literal_attribute_use_first_occurrence_wins() {
    // Same rule `parse_start_tag` already applies to a plain duplicate
    // attribute, extended to shorthand vs. literal: whichever spelling
    // comes first in *source order* wins, regardless of which kind it
    // is. Here both shorthand forms (`|checkbox`, `#a`) precede their
    // literal counterparts (`type="radio"`, `id="b"`), so the shorthand
    // values win -- not because shorthand is special-cased over
    // literal, just because it was read first.
    let mut d = Dom::new();
    let doc = parse_document(&mut d, r#"<input|checkbox type="radio" #a id="b">"#);
    let body = body_of(&d, doc);
    let inp = d.child_elements(body).next().unwrap();
    assert_eq!(d.get_attribute(inp, "type"), Some("checkbox"));
    assert_eq!(d.get_attribute(inp, "id"), Some("a"));
}

#[test]
fn self_closing_on_non_void_is_tolerated() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<div/><span>after</span>");
    let body = body_of(&d, doc);
    let kids: Vec<_> = names(&d, body);
    assert!(kids.contains(&"div".to_string()));
    assert!(kids.contains(&"span".to_string()));
}

#[test]
fn tag_names_lowercased_and_head_body_synthesised() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<DIV><P>Hi</P></DIV>");
    let body = body_of(&d, doc);
    assert_eq!(names(&d, body), vec!["div", "p"]);
    assert_eq!(d.text_content(body), "Hi");
}

#[test]
fn text_before_html_still_lands_in_body() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "loose text<p>more</p>");
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "loose textmore");
}

#[test]
fn dt_dd_and_option_imply_end_tags() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<dl><dt>a<dd>b<dt>c</dl>");
    let body = body_of(&d, doc);
    let dl = d.child_elements(body).next().unwrap();
    assert_eq!(d.child_elements(dl).count(), 3);

    let mut d2 = Dom::new();
    let doc2 = parse_document(&mut d2, "<select><option>a<option>b</select>");
    let body2 = body_of(&d2, doc2);
    let sel = d2.child_elements(body2).next().unwrap();
    assert_eq!(d2.child_elements(sel).count(), 2);
}

#[test]
fn unknown_and_malformed_entities_pass_through() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<p>100% &notareal; A&B &#xZZ; &# &amp</p>");
    let body = body_of(&d, doc);
    let txt = d.text_content(body);
    assert!(txt.contains("100%"));
    assert!(txt.contains("&notareal;")); // unknown named entity kept verbatim
    assert!(txt.contains("A&B"));
}

/// `NAMED_ENTITIES` is sorted (the binary search needs it) and matches
/// `site/src/content/docs/html/entities.md` entry for entry - a name added to one and not the
/// other fails here.
#[test]
fn named_entities_match_the_doc() {
    assert!(
        NAMED_ENTITIES.windows(2).all(|w| w[0].0 < w[1].0),
        "NAMED_ENTITIES must be sorted by name, without duplicates"
    );
    let doc_path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/src/content/docs/html/entities.md"
    );
    let doc = std::fs::read_to_string(doc_path).unwrap();
    // Greek upper/lowercase pairs share a row. Check each name and code
    // rather than silently dropping malformed entries or truncating a pair.
    let mut documented = Vec::new();
    for row in doc.lines().filter(|line| line.starts_with("| `&")) {
        let mut cells = row.split('|').skip(1);
        let names = cells.next().unwrap().split_whitespace();
        let mut codes = cells.nth(1).unwrap().split_whitespace();
        for name in names {
            let name = name.strip_prefix("`&").unwrap().strip_suffix(";`").unwrap();
            let hex = codes.next().unwrap().strip_prefix("U+").unwrap();
            let ch = char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap();
            documented.push((name.to_owned(), ch));
        }
        assert!(codes.next().is_none(), "{row}");
    }
    documented.sort();
    let table: Vec<(String, char)> = NAMED_ENTITIES
        .iter()
        .map(|&(n, c)| (n.to_string(), c))
        .collect();
    assert_eq!(documented, table);
    for &(name, ch) in NAMED_ENTITIES {
        assert_eq!(decode_entities(&format!("&{name};")), ch.to_string());
    }
}

/// The rules `site/src/content/docs/html/entities.md` states besides the table.
#[test]
fn documented_entity_rules() {
    // numeric: decimal, hex either case; invalid scalar values stay verbatim
    assert_eq!(decode_entities("&#8595;&#x2193;&#X2191;"), "↓↓↑");
    assert_eq!(decode_entities("&#xD800;"), "&#xD800;");
    assert_eq!(decode_entities("&#1114112;"), "&#1114112;");
    // known differences from HTML5's numeric rules (site/src/content/docs/html/entities.md)
    assert_eq!(decode_entities("&#0;"), "\u{0}");
    assert_eq!(decode_entities("&#150;"), "\u{96}");
    assert_eq!(decode_entities("&#+65;"), "A");
    // not supported: names outside the table, other case, no semicolon
    assert_eq!(decode_entities("&ohm; &bigstar;"), "&ohm; &bigstar;");
    assert_eq!(decode_entities("&darr; &dArr; &DARR;"), "↓ ⇓ &DARR;");
    assert_eq!(decode_entities("&AMP; &Amp;"), "&AMP; &Amp;");
    assert_eq!(decode_entities("&copy 2026"), "&copy 2026");

    // attribute values are decoded too; <script> / <style> aren't
    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<p title=\"a&mdash;b\">x</p><script>s = '&amp;'</script>",
    );
    let body = body_of(&d, doc);
    let mut kids = d.child_elements(body);
    let p = kids.next().unwrap();
    assert_eq!(d.get_attribute(p, "title"), Some("a—b"));
    let script = kids.next().unwrap();
    assert_eq!(d.text_content(script), "s = '&amp;'");
}

#[test]
fn textarea_keeps_raw_text_but_decodes_entities() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<textarea>a &amp; b < c</textarea>");
    let body = body_of(&d, doc);
    let ta = d.child_elements(body).next().unwrap();
    assert_eq!(d.text_content(ta), "a & b < c");
}

/// What's in `<html>` but outside `<head>` and `<body>` belongs to the body,
/// in order: an `<html>` without a `<body>` gets one holding it all.
#[test]
fn content_of_an_html_without_a_body_lands_in_one() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<html dir=rtl><p>a</p><div>b</div></html>");
    let body = body_of(&d, doc);
    assert!(d.node(body).as_element().is_some_and(|e| e.name == "body"));
    assert_eq!(names(&d, body), vec!["p", "div"]);
    let html = d.parent(body).unwrap();
    assert_eq!(d.child_elements(html).count(), 1, "only the body");

    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<html><head><style>p{}</style></head><p>a</p><body><p>b</p></body><p>c</p></html>",
    );
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "abc");
    let html = d.parent(body).unwrap();
    let head = d.child_elements(html).next().unwrap();
    assert_eq!(names(&d, head), vec!["style"], "the head keeps its own");
}

/// A `<body>` written without an `<html>` is the body - not a second one
/// beside an empty body made up for the loose content.
#[test]
fn a_body_without_an_html_is_the_one_body() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<body dir=rtl><p>a</p></body>");
    let body = body_of(&d, doc);
    assert_eq!(d.get_attribute(body, "dir"), Some("rtl"));
    assert_eq!(d.text_content(body), "a");
    let html = d.parent(body).unwrap();
    assert_eq!(d.child_elements(html).count(), 1, "one body");

    let mut d = Dom::new();
    let doc = parse_document(
        &mut d,
        "<head><title>t</title></head>x<body><p>a</p></body>",
    );
    let body = body_of(&d, doc);
    assert_eq!(d.text_content(body), "xa", "loose text before it too");
}

#[test]
fn body_of_creates_body_when_missing() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<head><title>x</title></head>");
    // body_of must still return a usable element
    let body = body_of(&d, doc);
    assert!(d.node(body).is_element());
}

#[test]
fn title_of_finds_a_bare_title_with_no_head_or_body() {
    // ADR-0058: <body> is optional in rwg; ensure_html_body sweeps any
    // loose top-level node that isn't itself head/body into a synthetic
    // <body> -- a bare <title> with no <head> around it lands inside
    // <body>, not <head>. title_of must not assume head/body position.
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<title>App</title><div>content</div>");
    let title = title_of(&d, doc).expect("title found without head/body");
    assert_eq!(d.text_content(title), "App");
    // confirm the premise: it really did end up inside <body>, not <head>
    let body = body_of(&d, doc);
    assert!(d.descendants_iter(body).any(|n| n == title));
}

#[test]
fn title_of_picks_the_first_in_document_order() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<title>First</title><title>Second</title>");
    let title = title_of(&d, doc).unwrap();
    assert_eq!(d.text_content(title), "First");
}

#[test]
fn title_of_none_when_absent() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<body><p>no title here</p></body>");
    assert!(title_of(&d, doc).is_none());
}

#[test]
fn title_with_element_children_parses_as_real_markup() {
    // ADR-0058: <title> is deliberately no longer RCDATA -- child tags
    // are real elements now, not literal text (a divergence from the
    // real HTML spec, where <title> is always RCDATA).
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<title>Tab <b>one</b></title>");
    let title = title_of(&d, doc).unwrap();
    assert_eq!(d.text_content(title), "Tab one");
    let b = d
        .child_elements(title)
        .find(|&c| d.node(c).as_element().is_some_and(|e| e.name == "b"));
    assert!(
        b.is_some(),
        "<b> must be a real child element, not literal text"
    );
}

#[test]
fn plain_title_is_still_just_text() {
    let mut d = Dom::new();
    let doc = parse_document(&mut d, "<title>Plain</title>");
    let title = title_of(&d, doc).unwrap();
    assert_eq!(d.child_elements(title).count(), 0, "no element children");
    assert_eq!(d.text_content(title), "Plain");
}

#[test]
fn known_html_element_table_is_sorted_and_recognises_tags() {
    assert!(
        KNOWN_HTML_ELEMENTS.windows(2).all(|w| w[0] < w[1]),
        "KNOWN_HTML_ELEMENTS is not sorted / has a duplicate"
    );
    for t in [
        "div", "span", "a", "table", "video", "search", "s", "wbr", "html",
    ] {
        assert!(is_known_html_element(t), "{t} should be known");
    }
    for t in ["user-card", "usercard", "my-widget", "root_ns", "x", ""] {
        assert!(!is_known_html_element(t), "{t} should be unknown");
    }
}
