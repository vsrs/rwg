use super::*;

#[test]
fn parses_and_orders_subject_first() {
    let list = parse_selector_list("div.card > a:hover .label").unwrap();
    assert_eq!(list.0.len(), 1);
    let parts = &list.0[0].complex.parts;
    // subject is `.label`
    assert_eq!(
        parts[0].0.simples,
        vec![SimpleSelector::Class("label".into())]
    );
    assert_eq!(parts[0].1, Some(Combinator::Descendant));
    // then `a:hover`
    assert!(
        parts[1]
            .0
            .simples
            .contains(&SimpleSelector::Type("a".into()))
    );
    assert_eq!(parts[1].1, Some(Combinator::Child));
    // then `div.card`, leftmost
    assert_eq!(parts[2].1, None);
}

#[test]
fn specificity_counts() {
    let s = &parse_selector_list("#x .y z").unwrap().0[0];
    assert_eq!(s.specificity, Specificity { a: 1, b: 1, c: 1 });
    let s2 = &parse_selector_list("a:hover[href]").unwrap().0[0];
    assert_eq!(s2.specificity, Specificity { a: 0, b: 2, c: 1 });
}

#[test]
fn nth_parsing() {
    assert_eq!(parse_nth_str("2n+1"), Some(Nth { a: 2, b: 1 }));
    assert_eq!(parse_nth_str("odd"), Some(Nth { a: 2, b: 1 }));
    assert_eq!(parse_nth_str("even"), Some(Nth { a: 2, b: 0 }));
    assert_eq!(parse_nth_str("3"), Some(Nth { a: 0, b: 3 }));
    assert_eq!(parse_nth_str("-n+3"), Some(Nth { a: -1, b: 3 }));
    assert!(Nth { a: 2, b: 1 }.matches(1));
    assert!(Nth { a: 2, b: 1 }.matches(3));
    assert!(!Nth { a: 2, b: 1 }.matches(2));
}

#[test]
fn attr_selectors_parse() {
    let s = &parse_selector_list("[data-x^=\"foo\" i]").unwrap().0[0];
    match &s.complex.parts[0].0.simples[0] {
        SimpleSelector::Attr {
            name,
            op,
            case_insensitive,
        } => {
            assert_eq!(name, "data-x");
            assert_eq!(op, &AttrMatch::Prefix("foo".into()));
            assert!(case_insensitive);
        }
        _ => panic!("expected attr selector"),
    }
}

#[test]
fn selector_list_multiple() {
    let list = parse_selector_list("a, b , c").unwrap();
    assert_eq!(list.0.len(), 3);
}

// --- a tiny DOM for exercising the matcher -------------------------

#[derive(Default, Clone)]
struct N {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, String)>,
    states: Vec<String>,
    parent: Option<usize>,
    empty: bool,
}

#[derive(Default)]
struct Tree {
    nodes: Vec<N>,
}

impl Tree {
    fn add(&mut self, tag: &str, parent: Option<usize>) -> usize {
        self.nodes.push(N {
            tag: tag.into(),
            parent,
            empty: true,
            ..Default::default()
        });
        let id = self.nodes.len() - 1;
        if let Some(p) = parent {
            self.nodes[p].empty = false;
        }
        id
    }
    fn id(&mut self, n: usize, v: &str) {
        self.nodes[n].id = Some(v.into());
    }
    fn class(&mut self, n: usize, v: &str) {
        self.nodes[n].classes.push(v.into());
    }
    fn attr(&mut self, n: usize, k: &str, v: &str) {
        self.nodes[n].attrs.push((k.into(), v.into()));
    }
    fn state(&mut self, n: usize, v: &str) {
        self.nodes[n].states.push(v.into());
    }
    fn el(&self, n: usize) -> El<'_> {
        El { t: self, n }
    }
    fn children(&self, p: Option<usize>) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| self.nodes[i].parent == p)
            .collect()
    }
}

#[derive(Clone, Copy)]
struct El<'a> {
    t: &'a Tree,
    n: usize,
}

impl El<'_> {
    fn me(&self) -> &N {
        &self.t.nodes[self.n]
    }
    fn siblings(&self) -> Vec<usize> {
        self.t.children(self.me().parent)
    }
}

impl ElementRef for El<'_> {
    fn parent(self) -> Option<Self> {
        self.me().parent.map(|p| El { t: self.t, n: p })
    }
    fn prev_sibling_element(self) -> Option<Self> {
        let sibs = self.siblings();
        let pos = sibs.iter().position(|&i| i == self.n)?;
        pos.checked_sub(1).map(|k| El {
            t: self.t,
            n: sibs[k],
        })
    }
    fn has_local_name(self, name: &str) -> bool {
        self.me().tag.eq_ignore_ascii_case(name)
    }
    fn has_id(self, id: &str) -> bool {
        self.me().id.as_deref() == Some(id)
    }
    fn has_class(self, class: &str) -> bool {
        self.me().classes.iter().any(|c| c == class)
    }
    fn attr(self, name: &str) -> Option<String> {
        self.me()
            .attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    }
    fn has_attr(self, name: &str) -> bool {
        self.me().attrs.iter().any(|(k, _)| k == name)
    }
    fn is_root(self) -> bool {
        self.me().parent.is_none()
    }
    fn is_empty_element(self) -> bool {
        self.me().empty
    }
    fn nth_child_index(self) -> u32 {
        self.siblings().iter().position(|&i| i == self.n).unwrap() as u32 + 1
    }
    fn nth_of_type_index(self) -> u32 {
        let tag = &self.me().tag;
        self.siblings()
            .iter()
            .filter(|&&i| &self.t.nodes[i].tag == tag)
            .position(|&i| i == self.n)
            .unwrap() as u32
            + 1
    }
    fn sibling_element_count(self) -> u32 {
        self.siblings().len() as u32
    }
    fn same_type_sibling_count(self) -> u32 {
        let tag = &self.me().tag;
        self.siblings()
            .iter()
            .filter(|&&i| &self.t.nodes[i].tag == tag)
            .count() as u32
    }
    fn has_state(self, state: &State) -> bool {
        self.me().states.iter().any(|s| s == state.as_str())
    }
}

fn m(sel: &str, t: &Tree, n: usize) -> bool {
    let list = parse_selector_list(sel).unwrap();
    list.0.iter().any(|s| matches(s, t.el(n)))
}

/// `parent { child }`, resolved and matched against `n` -- the same
/// two-step `parse -> resolve_nesting -> matches` a real nested rule goes
/// through in `parser.rs`.
fn m_nested(parent: &str, child: &str, t: &Tree, n: usize) -> bool {
    let p = parse_selector_list(parent).unwrap();
    let c = parse_selector_list(child).unwrap();
    let resolved = resolve_nesting(&p, &c);
    resolved.0.iter().any(|s| matches(s, t.el(n)))
}

#[test]
fn nesting_explicit_ampersand_merges_into_the_parent_compound() {
    let mut t = Tree::default();
    let card = t.add("div", None);
    t.class(card, "card");
    t.state(card, "hover");
    assert!(m_nested(".card", "&:hover", &t, card));
    t.nodes[card].states.clear();
    assert!(!m_nested(".card", "&:hover", &t, card));
}

#[test]
fn nesting_bare_selector_is_implicit_descendant_of_the_parent() {
    let mut t = Tree::default();
    let card = t.add("div", None);
    t.class(card, "card");
    let title = t.add("h2", Some(card));
    t.class(title, "title");
    // `.card { .title { ... } }` == `.card .title`
    assert!(m_nested(".card", ".title", &t, title));
    // a `.title` that is NOT inside `.card` must not match
    let stray = t.add("h2", None);
    t.class(stray, "title");
    assert!(!m_nested(".card", ".title", &t, stray));
}

#[test]
fn nesting_ampersand_with_combinator_reaches_further_than_a_child() {
    let mut t = Tree::default();
    let card = t.add("div", None);
    t.class(card, "card");
    let icon = t.add("i", Some(card));
    t.class(icon, "icon");
    // `.card { & > .icon { ... } }` == `.card > .icon`
    assert!(m_nested(".card", "& > .icon", &t, icon));
    let grandchild_wrap = t.add("span", Some(card));
    let deep_icon = t.add("i", Some(grandchild_wrap));
    t.class(deep_icon, "icon");
    assert!(!m_nested(".card", "& > .icon", &t, deep_icon));
}

#[test]
fn nesting_bare_ampersand_compound_splices_the_whole_parent_chain() {
    // `.a .b { & { ... } }` -- a compound that is *only* `&` must vanish,
    // leaving exactly the parent's own chain, not an extra empty step.
    let mut t = Tree::default();
    let a = t.add("div", None);
    t.class(a, "a");
    let b = t.add("div", Some(a));
    t.class(b, "b");
    assert!(m_nested(".a .b", "&", &t, b));
    assert!(!m_nested(".a .b", "&", &t, a));
}

#[test]
fn nesting_expands_the_full_n_by_m_comma_cross_product() {
    let mut t = Tree::default();
    let x = t.add("div", None);
    t.class(x, "b");
    t.state(x, "hover");
    // `.a, .b { &:hover, &:focus { ... } }` must match `.b:hover`
    assert!(m_nested(".a, .b", "&:hover, &:focus", &t, x));
    t.nodes[x].states.clear();
    assert!(!m_nested(".a, .b", "&:hover, &:focus", &t, x));
}

#[test]
fn nesting_specificity_adds_parent_and_child() {
    let parent = parse_selector_list("#id .cls").unwrap(); // a=1 b=1 c=0
    let child = parse_selector_list("&:hover").unwrap(); // a=0 b=1 c=0
    let resolved = resolve_nesting(&parent, &child);
    assert_eq!(resolved.0[0].specificity, Specificity { a: 1, b: 2, c: 0 });
}

#[test]
fn nesting_two_levels_deep_chains_correctly() {
    // `.card { .actions { button { &:hover { ... } } } }`
    let mut t = Tree::default();
    let card = t.add("div", None);
    t.class(card, "card");
    let actions = t.add("div", Some(card));
    t.class(actions, "actions");
    let button = t.add("button", Some(actions));
    t.state(button, "hover");

    let level1 = parse_selector_list(".card").unwrap();
    let level2 = resolve_nesting(&level1, &parse_selector_list(".actions").unwrap());
    let level3 = resolve_nesting(&level2, &parse_selector_list("button").unwrap());
    let level4 = resolve_nesting(&level3, &parse_selector_list("&:hover").unwrap());
    assert!(level4.0.iter().any(|s| matches(s, t.el(button))));

    // a button *outside* .card/.actions must not match
    let stray_button = t.add("button", None);
    t.state(stray_button, "hover");
    assert!(!level4.0.iter().any(|s| matches(s, t.el(stray_button))));
}

#[test]
fn unresolved_nesting_selector_fails_closed_rather_than_matching_everything() {
    // A `&` that was never spliced by `resolve_nesting` -- a stray
    // top-level `&`, or one buried inside `:is()/:where()/:not()`, which
    // resolve_nesting's splicing never descends into (ADR-0053's
    // documented v1 gap) -- must never itself match: `match_simple`'s
    // `SimpleSelector::Nesting => false` arm is the only thing standing
    // between "inert" and "matches every element".
    let mut t = Tree::default();
    let div = t.add("div", None);
    t.class(div, "card");

    // bare top-level `&`, never spliced by resolve_nesting
    assert!(!m("&", &t, div));

    // `&` as the sole argument of :is()/:where() means "matches
    // nothing", since match_compound([Nesting]) is always false and
    // Is/Where match when *any* argument matches.
    assert!(!m(":is(&)", &t, div));
    assert!(!m(":where(&)", &t, div));

    // :not(&) is the mirror image: negating an argument that never
    // matches means :not(&) matches *everything* -- still "fail closed"
    // for `&` itself, just inverted by :not()'s own semantics.
    assert!(m(":not(&)", &t, div));
}

#[test]
fn match_type_id_class_universal() {
    let mut t = Tree::default();
    let a = t.add("div", None);
    t.id(a, "main");
    t.class(a, "box");
    t.class(a, "hl");
    assert!(m("*", &t, a));
    assert!(m("div", &t, a));
    assert!(m("DIV", &t, a)); // type is case-insensitive
    assert!(m("#main", &t, a));
    assert!(m(".box.hl", &t, a));
    assert!(!m("span", &t, a));
    assert!(!m("#other", &t, a));
    assert!(!m(".missing", &t, a));
}

#[test]
fn match_combinators() {
    let mut t = Tree::default();
    let root = t.add("section", None);
    let a = t.add("div", Some(root));
    t.class(a, "card");
    let b = t.add("p", Some(a));
    let c = t.add("span", Some(b));
    t.class(c, "label");
    let _sib1 = t.add("i", Some(a));
    let sib2 = t.add("b", Some(a));

    assert!(m("section .label", &t, c)); // descendant
    assert!(m("div.card > p", &t, b)); // child
    assert!(!m("section > .label", &t, c)); // not a direct child
    assert!(m("p + i", &t, _sib1)); // next-sibling
    assert!(!m("p + b", &t, sib2)); // b is not immediately after p
    assert!(m("p ~ b", &t, sib2)); // later-sibling
    assert!(!m("x ~ b", &t, sib2));
    // combinator with no parent / no prev sibling
    assert!(!m("x > section", &t, root));
    assert!(!m("x + section", &t, root));
}

#[test]
fn match_attr_operators() {
    let mut t = Tree::default();
    let a = t.add("a", None);
    t.attr(a, "href", "https://Example.com/path");
    t.attr(a, "rel", "noopener noreferrer");
    t.attr(a, "lang", "en-GB");
    t.attr(a, "data-empty", "");

    assert!(m("[href]", &t, a));
    assert!(!m("[missing]", &t, a));
    assert!(m("[rel~=noopener]", &t, a));
    assert!(!m("[rel~=open]", &t, a));
    assert!(m("[lang|=en]", &t, a));
    assert!(m("[lang|=en-GB]", &t, a));
    assert!(!m("[lang|=e]", &t, a));
    assert!(m("[href^=https]", &t, a));
    assert!(m("[href$=path]", &t, a));
    assert!(m("[href*=Example]", &t, a));
    assert!(!m("[href*=example]", &t, a)); // case-sensitive by default
    assert!(m("[href*=example i]", &t, a)); // ...unless `i`
    assert!(m("[href=\"https://Example.com/path\"]", &t, a));
    // empty needle never matches for substring-family ops
    assert!(!m("[rel~='']", &t, a));
}

#[test]
fn match_structural_pseudos() {
    let mut t = Tree::default();
    let root = t.add("html", None);
    let p1 = t.add("p", Some(root));
    let d1 = t.add("div", Some(root));
    let p2 = t.add("p", Some(root));
    let d2 = t.add("div", Some(root));
    let only = t.add("span", Some(d2));

    assert!(m(":root", &t, root));
    assert!(!m(":root", &t, p1));
    assert!(m("p:first-child", &t, p1));
    assert!(m("div:last-child", &t, d2));
    assert!(!m("div:last-child", &t, d1));
    assert!(m("span:only-child", &t, only));
    assert!(m("p:first-of-type", &t, p1));
    assert!(m("div:last-of-type", &t, d2));
    assert!(m("span:only-of-type", &t, only));
    assert!(m("div:empty", &t, d1));
    assert!(!m("div:empty", &t, d2));
    // nth-child / nth-last-child
    assert!(m("p:nth-child(1)", &t, p1));
    assert!(m("div:nth-child(2n)", &t, d1)); // index 2
    assert!(m("p:nth-child(odd)", &t, p1));
    assert!(m(":nth-last-child(1)", &t, d2));
    // nth-of-type / nth-last-of-type: counts only same-tag siblings, not
    // every element sibling like nth-child does -- p2 is the 2nd <p>
    // (1st among <div>s doesn't apply to it) despite being the 4th
    // element child overall.
    assert!(m("p:nth-of-type(1)", &t, p1));
    assert!(m("p:nth-of-type(2)", &t, p2));
    assert!(!m("p:nth-of-type(1)", &t, p2));
    assert!(m("div:nth-of-type(2)", &t, d2));
    assert!(m("p:nth-last-of-type(1)", &t, p2));
    assert!(m("div:nth-last-of-type(1)", &t, d2));
    assert!(!m("div:nth-last-of-type(1)", &t, d1));
}

#[test]
fn match_state_and_functional_pseudos() {
    let mut t = Tree::default();
    let a = t.add("button", None);
    t.state(a, "hover");
    t.class(a, "primary");
    let b = t.add("input", Some(a));
    t.state(b, "disabled");

    assert!(m(":hover", &t, a));
    assert!(m("button:hover.primary", &t, a));
    assert!(!m(":focus", &t, a));
    assert!(m(":enabled", &t, a)); // no "disabled" state
    assert!(m(":disabled", &t, b));
    assert!(!m(":enabled", &t, b));
    // :not / :is / :where
    assert!(m("button:not(.secondary)", &t, a));
    assert!(!m("button:not(.primary)", &t, a));
    assert!(m(":is(button, a)", &t, a));
    assert!(!m(":is(a, span)", &t, a));
    assert!(m(":where(.primary)", &t, a));
}

#[test]
fn nth_matches_negative_a() {
    // -n+3 -> first three (1-based indices)
    let nth = Nth { a: -1, b: 3 };
    assert!(nth.matches(1) && nth.matches(2) && nth.matches(3));
    assert!(!nth.matches(4));
}

#[test]
fn specificity_ordering_and_as_u32() {
    let id = parse_selector_list("#a").unwrap().0[0].specificity;
    let cls = parse_selector_list(".a.b").unwrap().0[0].specificity;
    let typ = parse_selector_list("a b c").unwrap().0[0].specificity;
    assert!(id > cls && cls > typ);
    assert!(id.as_u32() > cls.as_u32());
    // :where contributes 0; :is contributes its max arg
    let w = parse_selector_list(":where(#x) a").unwrap().0[0].specificity;
    assert_eq!(w, Specificity { a: 0, b: 0, c: 1 });
    let i = parse_selector_list(":is(#x, .y) a").unwrap().0[0].specificity;
    assert_eq!(i.a, 1);
}

#[test]
fn parse_errors_and_pseudo_elements() {
    assert!(parse_selector_list("").is_err() || parse_selector_list("").unwrap().0.is_empty());
    assert!(parse_selector_list("div >").is_err());
    assert!(parse_selector_list("[unclosed").is_err());
    assert!(parse_selector_list("a >> b").is_err());
    // a pseudo-element is recorded and the selector never matches an element
    let list = parse_selector_list("p::before").unwrap();
    assert_eq!(list.0[0].has_pseudo_element.as_deref(), Some("before"));
    let mut t = Tree::default();
    let p = t.add("p", None);
    assert!(!matches(&list.0[0], t.el(p)));
}

#[test]
fn nth_string_forms() {
    assert_eq!(parse_nth_str("2n"), Some(Nth { a: 2, b: 0 }));
    assert_eq!(parse_nth_str("n"), Some(Nth { a: 1, b: 0 }));
    assert_eq!(parse_nth_str("-n"), Some(Nth { a: -1, b: 0 }));
    assert_eq!(parse_nth_str("+n"), Some(Nth { a: 1, b: 0 }));
    assert_eq!(parse_nth_str("n+2"), Some(Nth { a: 1, b: 2 }));
    assert_eq!(parse_nth_str("2n - 1"), Some(Nth { a: 2, b: -1 }));
    assert_eq!(parse_nth_str("ODD"), Some(Nth { a: 2, b: 1 }));
    assert_eq!(parse_nth_str("7"), Some(Nth { a: 0, b: 7 }));
    assert_eq!(parse_nth_str("-3"), Some(Nth { a: 0, b: -3 }));
    assert_eq!(parse_nth_str("garbage"), None);
    assert_eq!(parse_nth_str("xn+y"), None);
    // a == 0 -> matches exactly b
    assert!(Nth { a: 0, b: 3 }.matches(3) && !Nth { a: 0, b: 3 }.matches(2));
}

#[test]
fn all_attr_operators_parse_with_string_and_ident_values() {
    for (src, want) in [
        ("[x]", AttrMatch::Exists),
        ("[x=y]", AttrMatch::Equals("y".into())),
        ("[x~='y']", AttrMatch::Includes("y".into())),
        ("[x|=y]", AttrMatch::DashMatch("y".into())),
        ("[x^=\"y\"]", AttrMatch::Prefix("y".into())),
        ("[x$=y]", AttrMatch::Suffix("y".into())),
        ("[x*=y]", AttrMatch::Substring("y".into())),
    ] {
        let s = &parse_selector_list(src).unwrap().0[0];
        match &s.complex.parts[0].0.simples[0] {
            SimpleSelector::Attr { op, .. } => assert_eq!(op, &want, "{src}"),
            other => panic!("{src} -> {other:?}"),
        }
    }
    // a bad operator is a parse error
    assert!(parse_selector_list("[x!=y]").is_err());
}

#[test]
fn nested_not_is_where_parse_and_match() {
    let mut t = Tree::default();
    let a = t.add("div", None);
    t.class(a, "on");
    // :not(:is(.off, .disabled))
    assert!(matches(
        &parse_selector_list("div:not(:is(.off, .disabled))")
            .unwrap()
            .0[0],
        t.el(a)
    ));
    // :where with a compound list
    assert!(matches(
        &parse_selector_list(":where(span.on, div.on)").unwrap().0[0],
        t.el(a)
    ));
    // an empty :not() list is a parse error
    assert!(parse_selector_list("div:not()").is_err());
}

#[test]
fn universal_and_combined_compounds() {
    let mut t = Tree::default();
    let a = t.add("p", None);
    t.id(a, "x");
    t.class(a, "y");
    t.state(a, "hover");
    assert!(m("*#x.y:hover", &t, a));
    assert!(m("p#x", &t, a));
    assert!(!m("p#z", &t, a));
    // specificity of a compound with all kinds
    let s = parse_selector_list("*#x.y[data]:hover::after").unwrap().0[0].clone();
    assert_eq!(s.specificity, Specificity { a: 1, b: 3, c: 1 });
    assert_eq!(s.has_pseudo_element.as_deref(), Some("after"));
}

#[test]
fn selector_parser_error_paths() {
    // every distinct `Err(SelectorParseError(..))` body in the grammar
    for bad in [
        "a@b",              // unexpected token after compound (no ws)
        ".",                // expected class name
        ".>",               // expected class name (got Delim)
        "p::",              // expected pseudo-element
        "p::1",             // expected pseudo-element (got Dimension/Number)
        ">",                // empty compound selector
        " ~ b",             // empty compound selector (leading combinator)
        "[=y]",             // expected attribute name
        "[a~b]",            // expected '=' after '~'
        "[a^b]",            // expected '=' after '^'
        "[a b]",            // unexpected token in attribute selector
        "[a=b zz]",         // expected ']' closing attribute selector
        "[a=]",             // expected attribute value
        "[a",               // expected attribute value / unterminated
        "a:",               // expected pseudo-class (got None)
        "a:(x)",            // expected pseudo-class (got LParen)
        "x:not(.a .b)",     // expected ',' or ')' in pseudo list
        "x:not()",          // empty compound selector inside :not
        "x:nth-child(foo)", // bad An+B
        "x:nth-child(n+)",  // bad An+B
        "div >",            // trailing combinator -> empty compound
        "a >> b",           // '>' then '>' -> empty compound
    ] {
        assert!(
            parse_selector_list(bad).is_err(),
            "expected parse error for {bad:?}"
        );
    }
}

#[test]
fn functional_pseudo_and_attr_flag_coverage() {
    // `:matches` is an alias of `:is`
    let mut t = Tree::default();
    let a = t.add("button", None);
    t.class(a, "primary");
    assert!(m(":matches(button, a)", &t, a));

    // unknown functional pseudo -> skip_to_rparen, recorded as a state, never matches
    assert!(!m("button:lang(en)", &t, a));
    // nested parens inside an unknown functional pseudo exercise skip_to_rparen depth
    assert!(parse_selector_list("button:xy(z(w))").is_ok());

    // attribute `s` (case-sensitive) flag is accepted and parses
    let s = &parse_selector_list("[href*=Example s]").unwrap().0[0];
    match &s.complex.parts[0].0.simples[0] {
        SimpleSelector::Attr {
            case_insensitive, ..
        } => assert!(!case_insensitive),
        other => panic!("{other:?}"),
    }
    // numeric attribute value goes through fmt_num
    let s = &parse_selector_list("[tabindex=0]").unwrap().0[0];
    match &s.complex.parts[0].0.simples[0] {
        SimpleSelector::Attr { op, .. } => assert_eq!(op, &AttrMatch::Equals("0".into())),
        other => panic!("{other:?}"),
    }
}

#[test]
fn nth_an_plus_b_all_forms_match() {
    let mut t = Tree::default();
    let root = t.add("ul", None);
    let kids: Vec<usize> = (0..6).map(|_| t.add("li", Some(root))).collect();

    // 2n+1 -> odd positions (1,3,5)
    assert!(m("li:nth-child(2n+1)", &t, kids[0]));
    assert!(!m("li:nth-child(2n+1)", &t, kids[1]));
    // 2n-1 -> same set as 2n+1
    assert!(m("li:nth-child(2n-1)", &t, kids[2]));
    // whitespace around the signs is tolerated
    assert!(m("li:nth-child( 2n + 1 )", &t, kids[4]));
    // -n+3 -> first three
    assert!(m("li:nth-child(-n+3)", &t, kids[2]));
    assert!(!m("li:nth-child(-n+3)", &t, kids[3]));
    // bare `n` -> every child
    assert!(m("li:nth-child(n)", &t, kids[5]));
    // even / odd keywords
    assert!(m("li:nth-child(even)", &t, kids[1]));
    assert!(m("li:nth-child(odd)", &t, kids[0]));
    // plain integer
    assert!(m("li:nth-child(4)", &t, kids[3]));
    // nth-last-child(2n) counting from the end
    assert!(m("li:nth-last-child(2n)", &t, kids[4]));
}

/// `:dir()` (ADR-0202): the nearest `dir` attribute up from the element,
/// else left-to-right.
#[test]
fn dir_follows_the_nearest_dir_attribute() {
    let mut t = Tree::default();
    let root = t.add("div", None);
    let rtl = t.add("section", Some(root));
    t.attr(rtl, "dir", "rtl");
    let inner = t.add("p", Some(rtl));
    let back = t.add("span", Some(inner));
    t.attr(back, "dir", "LTR");
    assert!(m(":dir(ltr)", &t, root) && !m(":dir(rtl)", &t, root));
    assert!(m(":dir(rtl)", &t, rtl) && m(":dir(rtl)", &t, inner));
    assert!(m(":dir(ltr)", &t, back));
    assert!(parse_selector_list(":dir(up)").is_err());
}
