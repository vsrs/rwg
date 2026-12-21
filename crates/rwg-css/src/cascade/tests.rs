use super::*;
use crate::properties::{
    BorderStyle, Display, FlexDirection, FlexWrap, FontStyle, Overflow, Position, Setter,
    TextAlign, VerticalAlign, Visibility, WhiteSpace,
};
use std::cell::RefCell;

/// One `var()` level: values and fallbacks spliced in as text, the
/// rest copied unchanged (non-ASCII included); an unresolved one is
/// empty, an unclosed one runs to the end.
#[test]
fn substitute_vars_splices_values_and_fallbacks() {
    let customs: Vec<crate::properties::CustomProp> = vec![
        ("--a".into(), "4px".into()),
        ("--b".into(), "var(--a)".into()),
    ];
    let d = rwg_diagnostics::Diagnostics::default();
    let sub = |s: &str| substitute_vars(s, &customs, "margin", &d);
    assert_eq!(sub("0 var(--a) «x» var( --a )"), "0 4px «x» 4px");
    assert_eq!(sub("var(--b)"), "var(--a)");
    assert_eq!(
        sub("calc(var(--z, calc(1px + 2px)) * 2)"),
        "calc(calc(1px + 2px) * 2)"
    );
    assert_eq!(sub("a var(--z) b"), "a  b");
    assert_eq!(sub("a var(--a"), "a 4px");
    assert_eq!(sub("no vars"), "no vars");
}

/// ADR-0133: the named states selectors test, nested ones too; the
/// cache follows the sheet set.
#[test]
fn uses_state_sees_every_tested_state() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "a:hover b { color: red } :is(p, :state(busy)) { color: red }                  :where(:not(:accesskeys)) u { color: red }",
        ),
    );
    use crate::state::{State, StateKind};
    for s in [
        State::Known(StateKind::Hover),
        State::custom("busy"),
        State::Known(StateKind::AccessKeys),
    ] {
        assert!(st.uses_state(&s), "{s}");
    }
    assert!(!st.uses_state(StateKind::Checked));
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("i:checked { color: red }"),
    );
    assert!(
        st.uses_state(StateKind::Checked),
        "a new sheet resets the cache"
    );
    st.clear();
    assert!(!st.uses_state(StateKind::Hover));
}

/// `clear` forgets the derived caches with the sheets: `@keyframes`
/// and whether any `@starting-style` rule exists (ADR-0108).
#[test]
fn clear_forgets_keyframes_and_starting_rules() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "@keyframes a { to { opacity: 0 } } @starting-style { .x { opacity: 0 } }",
        ),
    );
    assert!(st.keyframes("a").is_some());
    assert!(st.has_starting_style());
    st.clear();
    st.add_sheet(Origin::Author, Stylesheet::parse(".x { opacity: 1 }"));
    assert!(st.keyframes("a").is_none());
    assert!(!st.has_starting_style());
}

// --- a trivial in-memory element for testing the matcher/cascade ----------
#[derive(Clone)]
struct Node {
    tag: String,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, String)>,
    states: Vec<String>,
    parent: Option<usize>,
    prev: Option<usize>,
    index: u32,
    sib_count: u32,
    /// Test-only stand-in for `ElementRef::nearest_container`: rather
    /// than modelling real ancestor-tree-walking here too (exercised at
    /// the rwg-engine level, where the real implementation lives), a
    /// node just declares outright "querying from here finds this
    /// container" -- enough to test `container_matches`'s own condition
    /// evaluation and gating.
    container: Option<crate::selector::ContainerInfo>,
}
struct Tree {
    nodes: Vec<Node>,
}
#[derive(Clone, Copy)]
struct Ref<'a> {
    tree: &'a RefCell<Tree>,
    i: usize,
}
impl<'a> ElementRef for Ref<'a> {
    fn parent(self) -> Option<Self> {
        let p = self.tree.borrow().nodes[self.i].parent;
        p.map(|i| Ref { tree: self.tree, i })
    }
    fn prev_sibling_element(self) -> Option<Self> {
        let p = self.tree.borrow().nodes[self.i].prev;
        p.map(|i| Ref { tree: self.tree, i })
    }
    fn has_local_name(self, n: &str) -> bool {
        self.tree.borrow().nodes[self.i].tag.eq_ignore_ascii_case(n)
    }
    fn has_id(self, id: &str) -> bool {
        self.tree.borrow().nodes[self.i].id.as_deref() == Some(id)
    }
    fn has_class(self, c: &str) -> bool {
        self.tree.borrow().nodes[self.i]
            .classes
            .iter()
            .any(|x| x == c)
    }
    fn attr(self, n: &str) -> Option<String> {
        self.tree.borrow().nodes[self.i]
            .attrs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.clone())
    }
    fn has_attr(self, n: &str) -> bool {
        self.attr(n).is_some()
    }
    fn is_root(self) -> bool {
        self.tree.borrow().nodes[self.i].parent.is_none()
    }
    fn is_empty_element(self) -> bool {
        true
    }
    fn nth_child_index(self) -> u32 {
        self.tree.borrow().nodes[self.i].index
    }
    fn nth_of_type_index(self) -> u32 {
        self.tree.borrow().nodes[self.i].index
    }
    fn sibling_element_count(self) -> u32 {
        self.tree.borrow().nodes[self.i].sib_count
    }
    fn same_type_sibling_count(self) -> u32 {
        self.tree.borrow().nodes[self.i].sib_count
    }
    fn has_state(self, n: &crate::state::State) -> bool {
        self.tree.borrow().nodes[self.i]
            .states
            .iter()
            .any(|x| x == n.as_str())
    }
    fn nearest_container(self, name: Option<&str>) -> Option<crate::selector::ContainerInfo> {
        let info = self.tree.borrow().nodes[self.i].container.clone()?;
        (name.is_none() || info.name.as_deref() == name).then_some(info)
    }
    fn index_keys(self, f: &mut dyn FnMut(crate::selector::IndexKey<'_>)) -> bool {
        use crate::selector::IndexKey;
        let t = self.tree.borrow();
        let n = &t.nodes[self.i];
        f(IndexKey::Tag(&n.tag));
        if let Some(id) = &n.id {
            f(IndexKey::Id(id));
        }
        for c in &n.classes {
            f(IndexKey::Class(c));
        }
        true
    }
}

/// `Ref` without [`ElementRef::index_keys`]: the cascade tests every rule.
#[derive(Clone, Copy)]
struct Unindexed<'a>(Ref<'a>);
impl ElementRef for Unindexed<'_> {
    fn parent(self) -> Option<Self> {
        self.0.parent().map(Unindexed)
    }
    fn prev_sibling_element(self) -> Option<Self> {
        self.0.prev_sibling_element().map(Unindexed)
    }
    fn has_local_name(self, n: &str) -> bool {
        self.0.has_local_name(n)
    }
    fn has_id(self, id: &str) -> bool {
        self.0.has_id(id)
    }
    fn has_class(self, c: &str) -> bool {
        self.0.has_class(c)
    }
    fn attr(self, n: &str) -> Option<String> {
        self.0.attr(n)
    }
    fn has_attr(self, n: &str) -> bool {
        self.0.has_attr(n)
    }
    fn is_root(self) -> bool {
        self.0.is_root()
    }
    fn is_empty_element(self) -> bool {
        self.0.is_empty_element()
    }
    fn nth_child_index(self) -> u32 {
        self.0.nth_child_index()
    }
    fn nth_of_type_index(self) -> u32 {
        self.0.nth_of_type_index()
    }
    fn sibling_element_count(self) -> u32 {
        self.0.sibling_element_count()
    }
    fn same_type_sibling_count(self) -> u32 {
        self.0.same_type_sibling_count()
    }
    fn has_state(self, n: &crate::state::State) -> bool {
        self.0.has_state(n)
    }
    fn nearest_container(self, name: Option<&str>) -> Option<crate::selector::ContainerInfo> {
        self.0.nearest_container(name)
    }
}

#[test]
fn the_rule_index_gives_what_the_full_scan_gives() {
    // every kind of subject key, ancestors, lists, states, case, media,
    // `!important`, source order across two sheets
    let css_a = "* { margin-left: 1px }             div { color: #010101 } DIV.box { padding-left: 2px }             .box { color: #020202 } #main { color: #030303 }             .box .inner { color: #040404 } div > span { margin-top: 5px }             p, .x, #y { padding-top: 6px } [data-k] { padding-right: 7px }             :hover { color: #050505 } span:hover { margin-right: 8px }             .box:not(.x) { padding-bottom: 9px }             @media (min-width: 5000px) { .box { color: #060606 } }             .late { color: #070707 !important } p::before { color: #080808 }";
    let css_b = ".box { color: #090909 } span { color: #0a0a0a }             #main.box { margin-bottom: 11px }";
    let mut st = Stylist::new();
    st.add_sheet(Origin::UserAgent, Stylesheet::parse(css_a));
    st.add_sheet(Origin::Author, Stylesheet::parse(css_b));

    let mut nodes = vec![
        n("div"),
        n("DIV"),
        n("span"),
        n("p"),
        n("span"),
        n("section"),
    ];
    nodes[0].id = Some("main".into());
    nodes[0].classes = vec!["box".into(), "late".into()];
    nodes[1].classes = vec!["box".into(), "x".into()];
    nodes[1].parent = Some(0);
    nodes[2].classes = vec!["inner".into(), "x".into()];
    nodes[2].parent = Some(1);
    nodes[2].states = vec!["hover".into()];
    nodes[3].id = Some("y".into());
    nodes[3].attrs = vec![("data-k".into(), "1".into())];
    nodes[3].parent = Some(0);
    nodes[4].parent = Some(3);
    nodes[5].states = vec!["hover".into()];
    let tree = RefCell::new(Tree { nodes });

    let mut parents: Vec<ComputedStyle> = Vec::new();
    for i in 0..tree.borrow().nodes.len() {
        let parent = tree.borrow().nodes[i].parent.map(|p| parents[p].clone());
        let fast = st.compute(Ref { tree: &tree, i }, parent.as_ref(), &[]);
        let full = st.compute(Unindexed(Ref { tree: &tree, i }), parent.as_ref(), &[]);
        assert_eq!(fast, full, "node {i}");
        parents.push(fast);
    }
    // and it isn't vacuous: the rules did apply
    assert_eq!(parents[0].color, rwg_value::Color::rgb(7, 7, 7));
    assert_eq!(parents[1].padding.left, LengthValue::Dip(2.0));
    assert_eq!(parents[2].color, rwg_value::Color::rgb(0x0a, 0x0a, 0x0a));
    assert_eq!(parents[4].margin.top, LengthValue::Dip(0.0));
    assert_eq!(parents[5].color, rwg_value::Color::rgb(5, 5, 5));
}

#[test]
fn absent_attribute_rules_do_not_spill_candidates_for_an_unrelated_element() {
    let css: String = (0..40)
        .map(|i| format!("[data-unused-{i}] {{ color:red }}"))
        .collect();
    let sheet = Stylesheet::parse(&css);
    let index = crate::rule_index::RuleIndex::build(&sheet.rules);
    let tree = RefCell::new(Tree {
        nodes: vec![n("input")],
    });
    let mut candidates = SmallVec::new();
    assert!(index.candidates(Ref { tree: &tree, i: 0 }, &mut candidates));
    assert!(candidates.is_empty(), "absent attributes cannot match");
    assert!(
        !candidates.spilled(),
        "unrelated attribute rules must not allocate a candidate buffer"
    );
}

#[test]
fn indexed_attribute_subjects_keep_values_lists_negation_and_mutations() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "[missing] { color:red !important } [role=menuitem] { color:green } \
         [data-v~=two] { padding-top:2px } [data-v^=one] { padding-left:3px } \
         [lang|=en] { padding-right:4px } [data-s$=end i] { margin-top:5px } \
         [data-s*=MID i] { margin-left:6px } :not([missing]) { margin-right:7px } \
         [role], .other, [role=menuitem] { border-top-width:8px }",
        ),
    );
    let mut node = n("div");
    node.attrs = vec![
        ("role".into(), "menuitem".into()),
        ("data-v".into(), "one two".into()),
        ("lang".into(), "en-US".into()),
        ("data-s".into(), "start-middle-END".into()),
    ];
    let tree = RefCell::new(Tree { nodes: vec![node] });
    for clear in [false, true] {
        if clear {
            tree.borrow_mut().nodes[0].attrs.clear();
        }
        let element = Ref { tree: &tree, i: 0 };
        let indexed = st.compute(element, None, &[]);
        let full = st.compute(Unindexed(element), None, &[]);
        assert_eq!(indexed, full);
        assert_eq!(
            indexed.padding.top,
            LengthValue::Dip(if clear { 0.0 } else { 2.0 })
        );
        assert_eq!(
            indexed.margin.left,
            LengthValue::Dip(if clear { 0.0 } else { 6.0 })
        );
        assert_eq!(indexed.margin.right, LengthValue::Dip(7.0));
    }
}

/// ADR-0180: a pseudo-element's style comes from its own rules only,
/// matched against the owner (with ancestors and states), inheriting
/// from the owner's style; `None` when no rule selects it.
#[test]
fn pseudo_elements_cascade_on_their_own() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "p { color: #010101; padding-left: 3px } p::before { content: 'a'; margin-left: 2px }                 .x p::before { content: 'b' } p:hover::after { content: 'c' } p::after { color: #020202 }",
        ),
    );
    assert!(st.uses_pseudo("before") && st.uses_pseudo("after"));
    assert!(!st.uses_pseudo("marker"));
    let mut nodes = vec![n("div"), n("p")];
    nodes[0].classes = vec!["x".into()];
    nodes[1].parent = Some(0);
    let tree = RefCell::new(Tree { nodes });
    let p = Ref { tree: &tree, i: 1 };
    let owner = st.compute(p, None, &[]);
    let before = st.compute_pseudo(p, "before", &owner).unwrap();
    assert_eq!(
        before.raw_get("content"),
        Some("\"b\""),
        "the more specific rule"
    );
    assert_eq!(before.margin.left, LengthValue::Dip(2.0));
    assert_eq!(before.color, rwg_value::Color::rgb(1, 1, 1), "inherited");
    assert_eq!(before.padding.left, LengthValue::Dip(0.0), "not inherited");
    let after = st.compute_pseudo(p, "after", &owner).unwrap();
    assert_eq!(after.raw_get("content"), None, "no :hover");
    tree.borrow_mut().nodes[1].states = vec!["hover".into()];
    let after = st.compute_pseudo(p, "after", &owner).unwrap();
    assert_eq!(after.raw_get("content"), Some("\"c\""));
    let div = Ref { tree: &tree, i: 0 };
    assert!(st.compute_pseudo(div, "before", &owner).is_none());
    // the element itself never takes a pseudo-element's rules
    assert_eq!(owner.margin.left, LengthValue::Dip(0.0));
}

fn n(tag: &str) -> Node {
    Node {
        tag: tag.into(),
        id: None,
        classes: vec![],
        attrs: vec![],
        states: vec![],
        parent: None,
        prev: None,
        index: 1,
        sib_count: 1,
        container: None,
    }
}

#[test]
fn a_later_sheet_of_the_same_origin_wins_a_tie() {
    // the second sheet's rule is its first, the first sheet's its third:
    // the order is the sheet's, then the rule's (ADR-0200)
    let tree = RefCell::new(Tree {
        nodes: vec![n("p")],
    });
    let el = Ref { tree: &tree, i: 0 };
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::UserAgent,
        Stylesheet::parse("i { color: blue } b { color: green } p { color: red }"),
    );
    st.add_sheet(Origin::UserAgent, Stylesheet::parse("p { color: black }"));
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(0, 0, 0)
    );
}

#[test]
fn cascade_specificity_and_important() {
    let mut tree = Tree {
        nodes: vec![n("div")],
    };
    tree.nodes[0].classes = vec!["a".into()];
    tree.nodes[0].id = Some("x".into());
    let tree = RefCell::new(tree);
    let el = Ref { tree: &tree, i: 0 };

    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "div { color: black; width: 1px }
             .a  { color: green }
             #x  { color: blue }
             div { color: red !important }",
        ),
    );
    let cs = st.compute(el, None, &[]);
    // !important beats #id
    assert_eq!(cs.color, rwg_value::Color::rgb(255, 0, 0));
    assert!(matches!(cs.width, LengthValue::Dip(w) if w == 1.0));
}

#[test]
fn inheritance() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("body"), n("p")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    let st = {
        let mut s = Stylist::new();
        s.add_sheet(
            Origin::Author,
            Stylesheet::parse("body { color: #123456; font-size: 20px } p { margin: 5px }"),
        );
        s
    };
    let body = Ref { tree: &tree, i: 0 };
    let p = Ref { tree: &tree, i: 1 };
    let body_cs = st.compute(body, None, &[]);
    let p_cs = st.compute(p, Some(&body_cs), &[]);
    assert_eq!(p_cs.color, rwg_value::Color::rgb(0x12, 0x34, 0x56)); // inherited
    assert_eq!(p_cs.font_size, 20.0); // inherited
    assert!(matches!(p_cs.margin.top, LengthValue::Dip(5.0)));
}

/// `transition` and its longhands cascade into one set of lists
/// (ADR-0093): a later longhand overrides part of an earlier shorthand;
/// `none` or a zero duration leaves nothing to run; it isn't inherited.
#[test]
fn transition_cascades_into_lists() {
    use crate::transition::Easing;
    let tree = RefCell::new(Tree {
        nodes: vec![n("div"), n("p"), n("i"), n("b")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    tree.borrow_mut().nodes[2].parent = Some(1);
    tree.borrow_mut().nodes[3].parent = Some(0);
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "div { transition: opacity 300ms ease-out, color 1s cubic-bezier(0, 0, 1, 1) } \
             div { transition-duration: 200ms } \
             p { transition: none } \
             i { transition: opacity 0s }",
        ),
    );
    let cs = |i, parent: Option<&ComputedStyle>| st.compute(Ref { tree: &tree, i }, parent, &[]);
    let div = cs(0, None);
    let t = div.transition().expect("transitions");
    let o = t.get("opacity").unwrap();
    assert_eq!((o.duration, o.timing), (200.0, &Easing::EASE_OUT));
    let c = t.get("color").unwrap();
    assert_eq!(c.duration, 200.0, "one duration repeats for every property");
    assert_eq!(c.timing, &Easing::CubicBezier(0.0, 0.0, 1.0, 1.0));
    let p = cs(1, Some(&div));
    assert!(p.transition().is_none(), "none");
    let i = cs(2, Some(&p));
    assert!(i.transition().is_none(), "a zero duration runs nothing");
    let b = cs(3, Some(&div));
    assert!(b.transition().is_none(), "not inherited");
}

/// The rare blocks (ADR-0092): an element that sets none of their
/// properties carries none; restating an initial value allocates
/// nothing; a child shares its parent's inherited block (one pointer)
/// and starts its non-inherited one over; equality is by value.
#[test]
fn rare_blocks_stay_unallocated_and_shared() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("body"), n("p"), n("i")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    tree.borrow_mut().nodes[2].parent = Some(1);
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body { letter-spacing: 2px; z-index: 3; color: red } \
             p { cursor: pointer; z-index: auto; outline-offset: 0 } \
             i { letter-spacing: 2px }",
        ),
    );
    let cs = |i, parent: Option<&ComputedStyle>| st.compute(Ref { tree: &tree, i }, parent, &[]);
    let body = cs(0, None);
    let p = cs(1, Some(&body));
    let i = cs(2, Some(&p));

    assert!(body.rare.is_set() && body.rare_inherited.is_set());
    assert_eq!(body.rare().z_index, Some(3));
    assert_eq!(p.inh().letter_spacing, 2.0, "inherited");
    assert_eq!(p.inh().cursor.as_deref(), Some("pointer"));
    assert!(
        !p.rare.is_set(),
        "z-index: auto and outline-offset: 0 restate the initial values"
    );
    // `i` restates the inherited letter-spacing: still `p`'s block
    assert!(i.rare_inherited == p.rare_inherited);
    assert_eq!(i.inh().cursor.as_deref(), Some("pointer"));

    // value equality: an allocated block at its initial values equals none
    let mut a = ComputedStyle::initial();
    a.rare_mut().z_index = Some(1);
    a.rare_mut().z_index = None;
    assert!(a.rare.is_set());
    assert_eq!(a, ComputedStyle::initial());
    assert_eq!(a.diff_kind(&ComputedStyle::initial()), None);
}

/// `ComputedStyle` is interned per distinct style and cloned on every
/// cascade: it shouldn't grow by accident. Rarely-set properties go to
/// [`crate::RareStyle`] / [`crate::RareInherited`] (ADR-0092).
#[test]
fn computed_style_stays_small() {
    let size = std::mem::size_of::<ComputedStyle>();
    // 480 before ADR-0092
    // ADR-0328: only tree-enabled styles carry the shared caption-format pointer.
    let tree = usize::from(cfg!(feature = "tree")) * std::mem::size_of::<usize>();
    assert!(size <= 328 + tree, "ComputedStyle grew to {size} bytes");
}

#[test]
fn em_resolves_against_inherited_font_size() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("body"), n("p")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("body { font-size: 10px } p { font-size: 2em }"),
    );
    let body_cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    let p_cs = st.compute(Ref { tree: &tree, i: 1 }, Some(&body_cs), &[]);
    assert_eq!(p_cs.font_size, 20.0);
}

#[test]
fn media_query_gating() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    st.media.viewport_w = 500.0;
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "a { color: red }
             @media (min-width: 600px) { a { color: blue } }",
        ),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.color, rwg_value::Color::rgb(255, 0, 0));
    st.media.viewport_w = 800.0;
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.color, rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn nested_media_not_and_comma_are_evaluated_per_level_not_flattened() {
    // Regression guard: MediaQuery used to combine nested levels into
    // one string ("(outer) and (inner)") and hand that whole thing to
    // an evaluator whose `not`/comma-OR handling only looks at the very
    // start of the string. A nested `not screen` (wrapped in its own
    // parens by the combination) landed on neither "not print/screen"
    // nor a `key: value` feature, so it fell through to the bare-feature
    // "assume true" default -- a rule that should NEVER apply (this
    // engine always treats non-print as screen-like) always did.
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    st.media.viewport_w = 900.0; // satisfies the outer (min-width: 900px)
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "a { color: red }
             @media (min-width: 900px) {
                 @media not screen { a { color: blue } }
             }",
        ),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(
        cs.color,
        rwg_value::Color::rgb(255, 0, 0),
        "the nested `not screen` must never match, however the outer query resolves"
    );
}

fn container_info(
    container_type: crate::properties::ContainerType,
    name: Option<&str>,
    size: Option<(f32, f32)>,
) -> crate::selector::ContainerInfo {
    crate::selector::ContainerInfo {
        container_type,
        name: name.map(str::to_string),
        size,
    }
}

#[test]
fn container_query_gates_a_rule_on_the_containers_cached_size() {
    use crate::properties::ContainerType;
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    tree.borrow_mut().nodes[0].container = Some(container_info(
        ContainerType::InlineSize,
        None,
        Some((500.0, 100.0)),
    ));
    let el = Ref { tree: &tree, i: 0 };

    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { color: blue } @container (min-width: 400px) { a { color: red } }"),
    );
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(255, 0, 0),
        "500px container satisfies min-width: 400px"
    );

    tree.borrow_mut().nodes[0].container = Some(container_info(
        ContainerType::InlineSize,
        None,
        Some((300.0, 100.0)),
    ));
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(0, 0, 255),
        "300px container does not satisfy min-width: 400px -- falls back to the base rule"
    );
}

#[test]
fn container_query_name_must_match_the_nearest_containers_name() {
    use crate::properties::ContainerType;
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    tree.borrow_mut().nodes[0].container = Some(container_info(
        ContainerType::InlineSize,
        Some("other"),
        Some((500.0, 100.0)),
    ));
    let el = Ref { tree: &tree, i: 0 };

    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "a { color: blue } @container sidebar (min-width: 400px) { a { color: red } }",
        ),
    );
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(0, 0, 255),
        "the only container in scope is named `other`, not `sidebar`"
    );
}

#[test]
fn container_query_with_no_eligible_container_does_not_match() {
    // no `container` set on the test node at all -- `nearest_container`
    // returns `None`, same as a real ancestor chain with no
    // `container-type` anywhere.
    let el = Ref {
        tree: &RefCell::new(Tree {
            nodes: vec![n("a")],
        }),
        i: 0,
    };
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { color: blue } @container (min-width: 0px) { a { color: red } }"),
    );
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(0, 0, 255)
    );
}

#[test]
fn container_query_not_yet_laid_out_does_not_match() {
    use crate::properties::ContainerType;
    // a container exists but hasn't been through a layout pass yet
    // (`size: None`) -- treated as "doesn't match", not a guess.
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    tree.borrow_mut().nodes[0].container =
        Some(container_info(ContainerType::InlineSize, None, None));
    let el = Ref { tree: &tree, i: 0 };
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { color: blue } @container (min-width: 0px) { a { color: red } }"),
    );
    assert_eq!(
        st.compute(el, None, &[]).color,
        rwg_value::Color::rgb(0, 0, 255)
    );
}

#[test]
fn container_query_not_and_comma_evaluate_like_media() {
    use crate::properties::ContainerType;
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    tree.borrow_mut().nodes[0].container = Some(container_info(
        ContainerType::Size,
        None,
        Some((300.0, 50.0)),
    ));
    let el = Ref { tree: &tree, i: 0 };
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "a { color: blue } \
             @container not (min-width: 400px) { a { color: red } } \
             @container (min-width: 1px) and (max-height: 100px) { a { background-color: #0f0 } }",
        ),
    );
    let cs = st.compute(el, None, &[]);
    assert_eq!(
        cs.color,
        rwg_value::Color::rgb(255, 0, 0),
        "not (min-width: 400px) on a 300px container"
    );
    assert_eq!(
        cs.background_color,
        rwg_value::Color::rgb(0, 255, 0),
        "both `and` terms are true"
    );
}

#[test]
fn has_container_queries_is_false_until_the_feature_is_actually_used() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { color: red } .b:hover { color: blue }"),
    );
    assert!(!st.has_container_queries());

    let mut st_at_rule = Stylist::new();
    st_at_rule.add_sheet(
        Origin::Author,
        Stylesheet::parse("@container (min-width: 1px) { a { color: red } }"),
    );
    assert!(st_at_rule.has_container_queries());

    let mut st_type = Stylist::new();
    st_type.add_sheet(
        Origin::Author,
        Stylesheet::parse(".card { container-type: inline-size }"),
    );
    assert!(st_type.has_container_queries());
}

#[test]
fn inline_beats_author() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    st.add_sheet(Origin::Author, Stylesheet::parse("a { color: red }"));
    let inline = crate::parser::parse_inline_style("color: green");
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &inline);
    assert_eq!(cs.color, rwg_value::Color::rgb(0, 128, 0));
}

#[test]
fn var_substitution_in_raw_bag() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { --pad: 4px; background-position: var(--pad) var(--pad) }"),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.raw_get("background-position"), Some("4px 4px"));
}

/// `rules` on a two-node tree (`div.root > a`): the child's style,
/// computed from the parent's.
fn child_style(rules: &str, inline: &str) -> ComputedStyle {
    let tree = RefCell::new(Tree {
        nodes: vec![n("div"), n("a")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    tree.borrow_mut().nodes[0].classes = vec!["root".into()];
    tree.borrow_mut().nodes[1].classes = vec!["b".into()];
    let mut st = Stylist::new();
    st.add_sheet(Origin::Author, Stylesheet::parse(rules));
    let parent = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    let inline = crate::parser::parse_inline_style(inline);
    st.compute(Ref { tree: &tree, i: 1 }, Some(&parent), &inline)
}

#[test]
fn var_works_in_typed_longhands_with_inherited_customs_and_fallbacks() {
    let cs = child_style(
        ".root { --s: 16px; --c: #102030 }              a { width: var(--s); height: var(--missing, 7px); color: var(--c) }",
        "",
    );
    assert_eq!(cs.width, LengthValue::Dip(16.0), "inherited custom");
    assert_eq!(cs.height, LengthValue::Dip(7.0), "fallback");
    assert_eq!(cs.color, rwg_value::Color::rgb(0x10, 0x20, 0x30));
}

#[test]
fn custom_properties_inherit_and_an_override_does_not_touch_the_parent() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("div"), n("a")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("div { --s: 1px; --t: 2px } a { --s: 9px }"),
    );
    let parent = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    let child = st.compute(Ref { tree: &tree, i: 1 }, Some(&parent), &[]);
    assert_eq!(child.custom_get("--t"), Some("2px"), "inherited");
    assert_eq!(child.custom_get("--s"), Some("9px"), "own value wins");
    assert_eq!(parent.custom_get("--s"), Some("1px"), "parent untouched");
}

#[test]
fn var_works_in_shorthands_and_chains() {
    let cs = child_style(
        ".root { --p: 3px; --q: var(--p) }              a { padding: var(--q) 5px; border: 2px solid var(--col, #ff0000) }",
        "",
    );
    assert_eq!(cs.padding.top, LengthValue::Dip(3.0), "custom -> custom");
    assert_eq!(cs.padding.right, LengthValue::Dip(5.0));
    assert_eq!(cs.border_width.left, 2.0);
    assert_eq!(cs.border_color.left, rwg_value::Color::rgb(255, 0, 0));
}

#[test]
fn a_var_declaration_competes_by_priority_like_any_other() {
    // the more specific plain rule wins over a less specific var() one...
    let cs = child_style("a.b { width: 10px } a { width: var(--s, 99px) }", "");
    assert_eq!(cs.width, LengthValue::Dip(10.0));
    // ...and a more specific var() rule wins over a plain one
    let cs = child_style("a { width: 10px } a.b { width: var(--s, 99px) }", "");
    assert_eq!(cs.width, LengthValue::Dip(99.0));
    // the element's own custom property, set in a lower-priority rule
    // than the one using it, is still seen
    let cs = child_style("a.b { width: var(--w) } a { --w: 21px }", "");
    assert_eq!(cs.width, LengthValue::Dip(21.0));
}

/// ADR-0055 noted `color-mix(in srgb, var(--x) 40%, white)` failed to
/// parse (typed values were parsed before customs were known); a
/// `Pending` declaration (ADR-0073) substitutes first, so it works.
/// `brand()` -> a colour, `gap()` -> 12px: what a host would register.
struct Fixed(rwg_value::Value);
impl CssFunction for Fixed {
    fn evaluate(
        &self,
        _: &crate::functions::CssFunctionCall,
        _: &mut crate::functions::CssEvaluator<'_>,
        _: crate::functions::CssExpectedType,
        _: &crate::functions::CssEvalContext,
    ) -> Result<rwg_value::Value, CssFunctionError> {
        Ok(self.0.clone())
    }
}

#[test]
fn registered_functions_evaluate_in_typed_properties() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("div")],
    });
    let sheet = Stylesheet::parse(
        "div { color: brand(); padding: gap() 1px; \
         width: max(gap(), 5px); background-color: nope() }",
    );
    let mut st = Stylist::new();
    let blue = rwg_value::Color::rgb(0, 0, 255);
    st.register_css_function("brand", Fixed(rwg_value::Value::Color(blue)))
        .unwrap();
    st.register_css_function("gap", Fixed(rwg_value::Value::dip(12.0)))
        .unwrap();
    // a built-in name can't be taken over
    assert!(
        st.register_css_function("max", Fixed(rwg_value::Value::Null))
            .is_err()
    );
    st.add_sheet(Origin::Author, sheet);
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.color, blue);
    assert_eq!(cs.padding.top, LengthValue::Dip(12.0));
    assert_eq!(cs.padding.left, LengthValue::Dip(1.0));
    assert_eq!(cs.width, LengthValue::Dip(12.0));
    // nobody knows `nope()`: the declaration is dropped
    assert_eq!(
        cs.background_color,
        ComputedStyle::initial().background_color
    );

    // another stylist doesn't see this one's functions
    let mut other = Stylist::new();
    other.add_sheet(Origin::Author, Stylesheet::parse("div { color: brand() }"));
    let cs = other.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_ne!(cs.color, blue);
}

/// ADR-0138: a colour function with its own parser gets its argument
/// text as a property's value and as `color-mix()`'s argument; its
/// error, and an unknown function's, reach the diagnostics.
#[test]
fn colour_source_parser_runs_top_level_and_nested() {
    use crate::functions::CssColorSource;
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    /// red when its arguments carry an alpha after `/`
    struct Slashy(std::rc::Rc<RefCell<Vec<String>>>);
    impl CssFunction for Slashy {
        fn evaluate_color_source(
            &self,
            source: &CssColorSource<'_>,
        ) -> Option<Result<rwg_value::Color, CssFunctionError>> {
            self.0.borrow_mut().push(source.text().to_string());
            Some(if source.text().contains('/') {
                Ok(rwg_value::Color::rgb(255, 0, 0))
            } else {
                Err(CssFunctionError::new("needs a slash"))
            })
        }
        fn evaluate(
            &self,
            _: &crate::functions::CssFunctionCall,
            _: &mut crate::functions::CssEvaluator<'_>,
            _: crate::functions::CssExpectedType,
            _: &crate::functions::CssEvalContext,
        ) -> Result<rwg_value::Value, CssFunctionError> {
            Err(CssFunctionError::new(
                "unreachable: the source parser decides",
            ))
        }
    }

    let tree = RefCell::new(Tree {
        nodes: vec![n("div")],
    });
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let mut st = Stylist::new();
    let sink = Arc::new(Recording::default());
    st.set_diagnostics(Diagnostics::new(sink.clone()));
    st.register_css_function("slashy", Slashy(seen.clone()))
        .unwrap();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "div { color: slashy(1 2/50%);              border-top-color: color-mix(in srgb, slashy(1 2/50%), blue);              background-color: slashy(1 2); outline-color: nope() }",
        ),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    let red = rwg_value::Color::rgb(255, 0, 0);
    let blue = rwg_value::Color::rgb(0, 0, 255);
    assert_eq!(cs.color, red);
    assert_eq!(cs.border_color.top, red.lerp(blue, 0.5));
    assert_eq!(
        cs.background_color,
        ComputedStyle::initial().background_color
    );
    let mut seen = seen.borrow().clone();
    seen.sort();
    // as written for the property; written back from the parsed call
    // inside color-mix()
    let mut want = ["1 2/50%", "1 2 / 50%", "1 2"].map(String::from).to_vec();
    want.sort();
    assert_eq!(seen, want);
    let recorded = sink.0.lock().unwrap();
    let messages: Vec<&str> = recorded
        .iter()
        .filter(|d| d.target == "css.functions")
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("slashy(): needs a slash"))
    );
    assert!(messages.iter().any(|m| m.contains("nope()")));
}

#[test]
fn mixed_unit_calc_resolves_in_the_cascade() {
    let cs = child_style(
        ".root { font-size: 10px; --g: 4px }              a { font-size: calc(120% + 2px); width: calc(1em + 2px);                  padding-left: max(10px, 2em); padding-top: calc(var(--g) * 2 + 1em);                  margin: calc(1em - 4px) 0; margin-left: calc(50% - 10px);                  height: calc(25% * 2) }",
        "",
    );
    // font-size: % and em of the parent's 10px
    assert_eq!(cs.font_size, 14.0);
    // everything else: em of the element's own 14px
    assert_eq!(cs.width, LengthValue::Dip(16.0));
    assert_eq!(cs.padding.left, LengthValue::Dip(28.0));
    assert_eq!(cs.padding.top, LengthValue::Dip(22.0));
    assert_eq!(cs.margin.top, LengthValue::Dip(10.0));
    // a percentage is left for layout (ADR-0079 stage 2)
    assert_eq!(cs.margin.left, LengthValue::calc(-10.0, 50.0).unwrap());
    // one unit: kept as is, resolved by layout
    assert_eq!(cs.height, LengthValue::Percent(50.0));
}

#[test]
fn var_inside_color_mix_resolves() {
    let cs = child_style(
        ".root { --c: #000000 } a { color: color-mix(in srgb, var(--c) 50%, #ffffff) }",
        "",
    );
    let c = cs.color;
    assert!(
        (126..=129).contains(&c.r) && c.r == c.g && c.g == c.b,
        "{c:?}"
    );
}

#[test]
fn var_in_font_size_feeds_em_and_works_inline() {
    let cs = child_style(
        ".root { --fs: 20px } a { font-size: var(--fs); padding-left: 2em }",
        "width: var(--fs)",
    );
    assert_eq!(cs.font_size, 20.0);
    // `em` resolves against the var()-set font size at use time
    assert_eq!(cs.padding.left, LengthValue::Em(2.0));
    assert_eq!(cs.width, LengthValue::Dip(20.0), "inline style");
}

#[test]
fn unresolved_var_is_reported_through_diagnostics() {
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    let sink = Arc::new(Recording::default());
    st.set_diagnostics(Diagnostics::new(sink.clone()));
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { background-position: var(--missing) }"),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    // the declaration is ignored (invalid at computed-value time,
    // ADR-0073) - not a panic, not a stuck "var(...)" literal
    assert_eq!(cs.raw_get("background-position"), None);
    let recorded = sink.0.lock().unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].target, "css.cascade");
    assert!(
        recorded[0].message.contains("--missing"),
        "{:?}",
        recorded[0].message
    );
}

#[test]
fn display_none_parsed() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("a")],
    });
    let mut st = Stylist::new();
    st.add_sheet(Origin::Author, Stylesheet::parse("a { display: none }"));
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.display, Display::None);
    let _ = Setter::Display(Display::None);
}

#[test]
fn scrollbar_drag_is_local_to_each_scroll_container() {
    use crate::properties::ScrollbarDrag::{Deferred, Live};
    let tree = RefCell::new(Tree {
        nodes: vec![n("body"), n("div")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    for (value, expected) in [
        ("", Live),
        ("inherit", Deferred),
        ("initial", Live),
        ("unset", Live),
        ("var(--mode)", Deferred),
    ] {
        let mut st = Stylist::new();
        st.add_sheet(
            Origin::Author,
            Stylesheet::parse(&format!(
                "body {{ --mode: deferred; scrollbar-drag: deferred }}
                 div {{ scrollbar-drag: {value} }}"
            )),
        );
        let body = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
        let child = st.compute(Ref { tree: &tree, i: 1 }, Some(&body), &[]);
        assert_eq!(body.rare().scrollbar_drag, Deferred);
        assert_eq!(child.rare().scrollbar_drag, expected, "{value}");
    }
}

#[test]
fn scrollbar_properties_resolve_and_inherit() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("body"), n("div")],
    });
    tree.borrow_mut().nodes[1].parent = Some(0);
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "body { font-size: 10px; scrollbar-width: 1.2em; scrollbar-color: #111 #222 }
             div  { scrollbar-margin: auto 0 2px; scrollbar-thumb-margin: 1px 3px }",
        ),
    );
    let body_cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    let div_cs = st.compute(Ref { tree: &tree, i: 1 }, Some(&body_cs), &[]);

    // scrollbar-width / -color inherit (CSS standard)
    assert_eq!(body_cs.inh().scrollbar_width, 12.0); // 1.2em @ 10px
    assert_eq!(div_cs.inh().scrollbar_width, 12.0);
    assert_eq!(
        div_cs.inh().scrollbar_color.0,
        rwg_value::Color::rgb(0x11, 0x11, 0x11)
    );
    assert_eq!(
        div_cs.inh().scrollbar_color.1,
        rwg_value::Color::rgb(0x22, 0x22, 0x22)
    );

    // scrollbar-margin / -thumb-margin do NOT inherit
    assert_eq!(
        body_cs.rare().scrollbar_margin,
        crate::properties::ScrollbarMargin::DEFAULT
    );
    assert_eq!(div_cs.rare().scrollbar_margin.ends, None); // `auto` -> match radius
    assert_eq!(div_cs.rare().scrollbar_margin.inner, 0.0);
    assert_eq!(div_cs.rare().scrollbar_margin.outer, 2.0);
    assert_eq!(div_cs.rare().scrollbar_thumb_margin, (1.0, 3.0));

    // the inner (content-side) margin defaults to 0 so no double gap
    assert_eq!(crate::properties::ScrollbarMargin::DEFAULT.inner, 0.0);
}

fn one(tag: &str) -> RefCell<Tree> {
    RefCell::new(Tree {
        nodes: vec![n(tag)],
    })
}

#[test]
fn apply_setter_covers_many_longhands() {
    let tree = one("div");
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "div {
               position: relative; box-sizing: border-box;
               width: 100px; height: 40px; min-width: 10px; max-height: 90px;
               margin: 1px 2px; padding-left: 6px; top: 3px;
               border: 2px solid #f00; border-radius: 5px;
               overflow: auto; z-index: 7;
               display: flex; flex-direction: column; flex-wrap: wrap;
               flex-grow: 1; flex-shrink: 0; flex-basis: 20px; order: 2;
               justify-content: center; align-items: flex-start;
               align-self: center; align-content: space-between;
               row-gap: 3px; column-gap: 4px; gap: 5px;
               color: #010203; background-color: #040506;
               font-family: Menlo; font-size: 18px; font-weight: 700;
               font-style: italic; line-height: 1.5; text-align: right;
               white-space: nowrap; letter-spacing: 1px; vertical-align: super;
               text-indent: 2em;
               opacity: 0.25; visibility: hidden; cursor: pointer;
               box-shadow: 0 0 2px #000;
             }",
        ),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.position, Position::Relative);
    assert_eq!(cs.box_sizing, crate::properties::BoxSizing::BorderBox);
    assert!(matches!(cs.width, LengthValue::Dip(100.0)));
    assert!(matches!(cs.min_width, LengthValue::Dip(10.0)));
    assert!(matches!(cs.margin.right, LengthValue::Dip(2.0)));
    assert!(matches!(cs.padding.left, LengthValue::Dip(6.0)));
    assert!(matches!(cs.inset.top, LengthValue::Dip(3.0)));
    assert_eq!(cs.border_width.top, 2.0);
    assert_eq!(cs.border_style.top, BorderStyle::Solid);
    assert_eq!(cs.border_color.top, rwg_value::Color::rgb(255, 0, 0));
    assert_eq!(cs.border_radius.tl, 5.0);
    assert_eq!(cs.overflow_x, Overflow::Auto);
    assert_eq!(cs.rare().z_index, Some(7));
    assert_eq!(cs.display, Display::Flex);
    assert_eq!(cs.flex_direction, FlexDirection::Column);
    assert_eq!(cs.flex_wrap, FlexWrap::Wrap);
    assert_eq!(cs.flex_grow, 1.0);
    assert_eq!(cs.flex_shrink, 0.0);
    assert!(matches!(cs.flex_basis, LengthValue::Dip(20.0)));
    assert_eq!(cs.order, 2);
    assert_eq!(cs.justify_content, AlignKind::Center);
    assert_eq!(cs.align_items, AlignKind::FlexStart);
    assert_eq!(cs.color, rwg_value::Color::rgb(1, 2, 3));
    assert_eq!(cs.background_color, rwg_value::Color::rgb(4, 5, 6));
    assert!(cs.font_family.contains("Menlo"));
    assert_eq!(cs.font_size, 18.0);
    assert_eq!(cs.font_weight, 700);
    assert_eq!(cs.font_style, FontStyle::Italic);
    assert_eq!(cs.text_align, TextAlign::Right);
    assert_eq!(cs.white_space, WhiteSpace::Nowrap);
    assert_eq!(cs.inh().letter_spacing, 1.0);
    assert_eq!(cs.rare().vertical_align, VerticalAlign::Super);
    assert_eq!(cs.inh().text_indent, 36.0); // 2em @ 18px
    assert_eq!(cs.opacity, 0.25);
    assert_eq!(cs.visibility, Visibility::Hidden);
    assert_eq!(cs.inh().cursor.as_deref(), Some("pointer"));
    assert_eq!(cs.raw_get("box-shadow"), Some("0 0 2px #000"));
    assert!((cs.line_height_px() - 27.0).abs() < 1e-3);
    assert!(cs.is_flex_container());
    assert_eq!(cs.align_items_or(AlignKind::Stretch), AlignKind::FlexStart);
}

#[test]
fn align_items_or_falls_back_when_auto() {
    let mut s = ComputedStyle::initial();
    s.align_items = AlignKind::Auto;
    assert_eq!(s.align_items_or(AlignKind::Center), AlignKind::Center);
    assert!(!s.is_flex_container());
}

#[test]
fn media_term_evaluation() {
    let cx = MediaContext {
        viewport_w: 800.0,
        viewport_h: 600.0,
        dark: true,
        device_pixel_ratio: 2.0,
        ..Default::default()
    };

    assert!(eval_media("screen", &cx));
    assert!(eval_media("all", &cx));
    assert!(!eval_media("print", &cx));
    assert!(eval_media("(min-width: 600px)", &cx));
    assert!(!eval_media("(min-width: 900px)", &cx));
    assert!(eval_media("(max-width: 900px)", &cx));
    assert!(eval_media("(min-resolution: 192dpi)", &cx));
    assert!(eval_media("(max-resolution: 77dpcm)", &cx));
    assert!(!eval_media("(min-resolution: 3dppx)", &cx));
    assert!(eval_media("(min-height: 400px)", &cx));
    assert!(eval_media("(max-height: 700px)", &cx));
    assert!(eval_media("(prefers-color-scheme: dark)", &cx));
    assert!(!eval_media("(prefers-color-scheme: light)", &cx));
    assert!(eval_media("(min-resolution: 1.5dppx)", &cx));
    assert!(eval_media("(orientation: landscape)", &cx));
    assert!(!eval_media("(orientation: portrait)", &cx));
    assert!(eval_media("(hover)", &cx)); // a mouse hovers (ADR-0114)
    assert!(!eval_media("(unknown-feature: x)", &cx)); // unknown -> false
    // OR list, AND chain, and `not`
    assert!(eval_media("print, (min-width: 100px)", &cx));
    assert!(eval_media("screen and (min-width: 100px)", &cx));
    assert!(!eval_media("screen and (min-width: 5000px)", &cx));
    assert!(eval_media("not print", &cx));
    assert!(!eval_media("not screen", &cx));
}

#[test]
fn container_term_evaluation() {
    // Direct tests of `eval_container`'s own grammar (ADR-0054) --
    // `container_query_*` tests elsewhere in this module exercise the
    // end-to-end `container_matches`/`Stylist::compute` path; this
    // mirrors `media_term_evaluation` above at the same free-function
    // level, including the comma-OR branch that path never exercises.
    let (w, h) = (500.0, 300.0);
    assert!(eval_container("(min-width: 400px)", w, h));
    assert!(!eval_container("(min-width: 600px)", w, h));
    assert!(eval_container("(max-width: 600px)", w, h));
    assert!(!eval_container("(max-width: 400px)", w, h));
    assert!(eval_container("(min-height: 200px)", w, h));
    assert!(!eval_container("(min-height: 400px)", w, h));
    assert!(eval_container("(max-height: 400px)", w, h));
    assert!(!eval_container("(max-height: 200px)", w, h));
    assert!(!eval_container("(hover)", w, h)); // no media features (ADR-0114)
    assert!(!eval_container("(unknown-feature: x)", w, h)); // unknown -> false
    // OR list, AND chain, `not`
    assert!(eval_container(
        "(min-width: 999px), (max-width: 600px)",
        w,
        h
    ));
    assert!(!eval_container(
        "(min-width: 999px), (min-width: 999px)",
        w,
        h
    ));
    assert!(eval_container(
        "(min-width: 400px) and (max-height: 400px)",
        w,
        h
    ));
    assert!(!eval_container(
        "(min-width: 400px) and (max-height: 200px)",
        w,
        h
    ));
    assert!(eval_container("not (min-width: 999px)", w, h));
    assert!(!eval_container("not (min-width: 400px)", w, h));
}

#[test]
fn style_sharing_per_tag_blocklist() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "li:nth-child(2n) { color: red }
             p:first-of-type { color: green }
             span { color: black }
             div.card { color: blue }",
        ),
    );
    let sh = st.style_sharing();
    assert!(!sh.block_all);
    assert!(sh.allows("span")); // plain tag rule - safe
    assert!(sh.allows("div")); // tag + class - safe
    assert!(!sh.allows("li")); // :nth-child in key compound
    assert!(!sh.allows("p")); // :first-of-type in key compound
    // cached across calls; clear() resets
    let _ = st.style_sharing();
    st.clear();
    assert!(st.style_sharing().allows("li"));
}

#[test]
fn style_sharing_block_all_on_tagless_sibling_rule() {
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(".row + .row { color: blue }"),
    );
    // a position-dependent key compound with no tag -> nobody can share
    assert!(st.style_sharing().block_all);
    assert!(!st.style_sharing().allows("span"));
}

#[test]
fn origin_precedence_ua_below_author() {
    let tree = one("a");
    let mut st = Stylist::with_ua();
    st.add_sheet(Origin::Author, Stylesheet::parse("a { color: #abcdef }"));
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert_eq!(cs.color, rwg_value::Color::rgb(0xab, 0xcd, 0xef));
}

#[test]
fn custom_property_references_another_custom() {
    let tree = one("a");
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse("a { --a: 3px; --b: var(--a); transform: translateX(var(--b)) }"),
    );
    let cs = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
    assert!(cs.raw_get("transform").unwrap().contains("3px"));
}

/// ADR-0202: a logical side follows the element's own final `direction`
/// (set later in the same rule, or inherited), and competes with the
/// physical side it lands on by cascade order.
#[test]
fn logical_sides_follow_the_elements_direction() {
    use crate::properties::Direction;
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "p { margin-inline-start: 5px; padding-inline: 1px 2px; border-inline-end: 3px solid red;
                 inset-block: 4px 6px; margin-block-end: 7px }
             p.l { margin-left: 9px }
             #rtl { direction: rtl }",
        ),
    );
    let mut nodes = vec![n("div"), n("p"), n("p")];
    nodes[1].parent = Some(0);
    nodes[2].parent = Some(0);
    nodes[2].classes = vec!["l".into()];
    let tree = RefCell::new(Tree { nodes });
    let ltr = st.compute(Ref { tree: &tree, i: 1 }, None, &[]);
    assert_eq!(ltr.direction, Direction::Ltr);
    assert_eq!(ltr.margin.left, LengthValue::Dip(5.0));
    assert_eq!(
        (ltr.padding.left, ltr.padding.right),
        (LengthValue::Dip(1.0), LengthValue::Dip(2.0))
    );
    assert_eq!((ltr.border_width.right, ltr.border_width.left), (3.0, 0.0));
    assert_eq!(
        (ltr.inset.top, ltr.inset.bottom),
        (LengthValue::Dip(4.0), LengthValue::Dip(6.0))
    );
    assert_eq!(ltr.margin.bottom, LengthValue::Dip(7.0));
    // a later physical rule wins over the logical one on its side
    let later = st.compute(Ref { tree: &tree, i: 2 }, None, &[]);
    assert_eq!(later.margin.left, LengthValue::Dip(9.0));

    #[cfg(feature = "rtl")]
    {
        let mut rtl_tree = vec![n("div"), n("p")];
        rtl_tree[0].id = Some("rtl".into());
        rtl_tree[1].parent = Some(0);
        let tree = RefCell::new(Tree { nodes: rtl_tree });
        let div = st.compute(Ref { tree: &tree, i: 0 }, None, &[]);
        assert_eq!(div.direction, Direction::Rtl);
        let p = st.compute(Ref { tree: &tree, i: 1 }, Some(&div), &[]);
        assert_eq!(p.direction, Direction::Rtl, "inherited");
        assert_eq!(
            (p.margin.right, p.margin.left),
            (LengthValue::Dip(5.0), LengthValue::Dip(0.0))
        );
        assert_eq!(
            (p.padding.right, p.padding.left),
            (LengthValue::Dip(1.0), LengthValue::Dip(2.0))
        );
        assert_eq!((p.border_width.left, p.border_width.right), (3.0, 0.0));
        // the element's own direction, declared after the logical property
        let mut st2 = Stylist::new();
        st2.add_sheet(
            Origin::Author,
            Stylesheet::parse("p { margin-inline-end: 8px; direction: rtl }"),
        );
        let one = RefCell::new(Tree {
            nodes: vec![n("p")],
        });
        let own = st2.compute(Ref { tree: &one, i: 0 }, None, &[]);
        assert_eq!(own.margin.left, LengthValue::Dip(8.0));
    }
}

/// ADR-0257: any stylist - no document behind it - resolves `sys-color()`
/// and the system colour keywords from its palette, at cascade time, so a
/// change of palette shows in the next computation.
#[test]
fn a_stylist_resolves_system_colors_from_its_palette() {
    let tree = RefCell::new(Tree {
        nodes: vec![n("p")],
    });
    let el = Ref { tree: &tree, i: 0 };
    let mut st = Stylist::new();
    st.add_sheet(
        Origin::Author,
        Stylesheet::parse(
            "p { color: sys-color(highlight); background-color: color-mix(in srgb, AccentColor 50%, transparent) }",
        ),
    );
    let theme = crate::ua::default_system_colors(false);
    let s = st.compute(el, None, &[]);
    assert_eq!(Some(s.color), theme.highlight);
    let red = rwg_value::Color::rgb(255, 0, 0);
    assert!(st.set_system_colors(crate::system_colors::SystemColors {
        accent_color: Some(red),
        highlight: Some(red),
        ..Default::default()
    }));
    let s = st.compute(el, None, &[]);
    assert_eq!(s.color, red);
    let bg = s.background_color;
    assert!(bg.r == 255 && (bg.a as i32 - 128).abs() <= 1, "{bg:?}");
}

/// ADR-0266: which elements may have a `::before` / `::after` - by the
/// key its rule's subject is filed under; a `::selection` doesn't count,
/// a subject with no key makes every element ask, and so does an element
/// that can't list its keys, unless the rules are on tags only.
#[test]
fn which_elements_may_have_a_pseudo_element() {
    let mut nodes = vec![n("q"), n("div"), n("span"), n("p")];
    nodes[2].classes = vec!["tag".into()];
    nodes[3].id = Some("lede".into());
    let tree = RefCell::new(Tree { nodes });
    let at = |i| Ref { tree: &tree, i };
    let st = |css: &str| {
        let mut st = Stylist::new();
        st.add_sheet(Origin::UserAgent, Stylesheet::parse(css));
        st
    };
    let ua = st("q::before { content: 'x' } ::selection { color: red }");
    assert!(ua.may_have_pseudo(at(0)));
    assert!(!ua.may_have_pseudo(at(1)), "a ::selection rule isn't one");
    assert!(
        !ua.may_have_pseudo(Unindexed(at(1))),
        "tags are compared by name"
    );
    let keyed = st(".tag::after { content: 'x' } #lede::before { content: 'y' }");
    assert!(keyed.may_have_pseudo(at(2)) && keyed.may_have_pseudo(at(3)));
    assert!(!keyed.may_have_pseudo(at(0)));
    assert!(keyed.may_have_pseudo(Unindexed(at(0))), "no keys: may");
    assert!(st("*::before { content: '' }").may_have_pseudo(at(1)));
    assert!(!st("p { color: red }").may_have_pseudo(at(3)));
}
