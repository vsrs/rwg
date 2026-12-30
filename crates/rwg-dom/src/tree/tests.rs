use super::*;

#[test]
fn child_key_order_survives_removal_but_not_an_out_of_order_append() {
    let mut dom = Dom::new();
    let parent = dom.create_element("div");
    let a = dom.create_element("a");
    let b = dom.create_element("b");
    let c = dom.create_element("i");
    let ordered = |dom: &Dom| {
        dom.node(parent)
            .flags
            .contains(NodeFlags::CHILDREN_IN_KEY_ORDER)
    };
    for child in [a, b, c] {
        dom.append_child(parent, child);
    }
    dom.detach(b);
    assert!(ordered(&dom));
    dom.append_child(parent, b);
    assert!(!ordered(&dom));
    dom.detach(a);
    dom.detach(b);
    dom.detach(c);
    dom.append_child(parent, a);
    dom.append_child(parent, c);
    assert!(ordered(&dom));
    dom.insert_before(parent, c, Some(a));
    assert!(!ordered(&dom));
}

#[test]
fn builtin_states_use_distinct_bits_and_leave_custom_storage_empty() {
    let mut dom = Dom::new();
    let node = dom.create_element("div");
    let mut seen = StateFlags::EMPTY_OVERRIDE;
    for &kind in StateKind::ALL {
        let bit = StateFlags::of(kind);
        assert_eq!(bit.bits().count_ones(), 1);
        assert!(!seen.intersects(bit), "duplicate bit for {kind:?}");
        seen.insert(bit);
        dom.set_state(node, kind, true);
    }
    let el = dom.node(node).as_element().unwrap();
    assert_eq!(el.custom_states.capacity(), 0);
    for &kind in StateKind::ALL {
        assert!(dom.has_state(node, kind));
        assert!(dom.has_state(node, State::parse(kind.as_str())));
        dom.set_state(node, kind, false);
        assert!(!dom.has_state(node, kind));
    }
    assert!(dom.node(node).as_element().unwrap().states.is_empty());

    // Application states remain extensible beside the builtin bitset.
    let custom = State::custom("key-pressed");
    dom.set_state(node, &custom, true);
    dom.set_state(node, StateKind::KeyboardHover, true);
    dom.set_state(node, StateKind::KeyboardHover, false);
    assert!(dom.has_state(node, &custom));
    dom.set_state(node, &custom, false);
    assert!(!dom.has_state(node, &custom));
}

#[test]
fn state_word_only_widens_for_native_collections() {
    #[cfg(not(any(feature = "tree", feature = "table")))]
    assert_eq!(std::mem::size_of::<StateFlags>(), 4);
    #[cfg(any(feature = "tree", feature = "table"))]
    assert_eq!(std::mem::size_of::<StateFlags>(), 8);
}

#[test]
fn layout_input_revision_distinguishes_reorders_from_other_mutations() {
    let mut dom = Dom::new();
    let parent = dom.create_element("div");
    let a = dom.create_element("span");
    let b = dom.create_element("span");
    dom.append_child(dom.document(), parent);
    dom.append_child(parent, a);
    dom.append_child(parent, b);
    let epoch = dom.layout_inputs_epoch();
    dom.append_child(parent, a);
    dom.insert_before(parent, a, Some(b));
    dom.insert_before(parent, a, Some(a));
    assert_eq!(dom.children(parent).collect::<Vec<_>>(), vec![a, b]);
    assert_eq!(dom.layout_inputs_epoch(), epoch);
    dom.set_attribute(a, "CLASS", "paint-only");
    dom.set_attribute(a, "style", "color:red");
    assert_eq!(
        dom.layout_inputs_epoch(),
        epoch,
        "CSS is checked by style diffs"
    );
    dom.set_attribute(a, "size", "30");
    assert_ne!(dom.layout_inputs_epoch(), epoch);
    let epoch = dom.layout_inputs_epoch();
    dom.set_attribute(a, "size", "30");
    dom.remove_attribute(a, "absent");
    assert_eq!(
        dom.layout_inputs_epoch(),
        epoch,
        "unchanged attribute inputs"
    );
    let _ = dom.get_mut(a);
    assert_ne!(
        dom.layout_inputs_epoch(),
        epoch,
        "raw mutable access is conservative"
    );
    let epoch = dom.layout_inputs_epoch();
    dom.detach(a);
    dom.append_child(parent, a);
    assert_ne!(
        dom.layout_inputs_epoch(),
        epoch,
        "separate detach is not an atomic reorder"
    );
    let pseudo = dom.ensure_pseudo(a, Pseudo::Before);
    dom.set_pseudo_text(pseudo, "one");
    let epoch = dom.layout_inputs_epoch();
    assert!(!dom.set_pseudo_text(pseudo, "one"));
    assert_eq!(dom.layout_inputs_epoch(), epoch);
    assert!(dom.set_pseudo_text(pseudo, "two"));
    assert_ne!(dom.layout_inputs_epoch(), epoch);
}

/// ADR-0180: a pseudo-element node hangs off its owner without being
/// one of its children; dropping it leaves the children as they were;
/// removing the owner frees it.
#[test]
fn pseudo_nodes_live_beside_the_child_list() {
    let mut d = Dom::new();
    let root = d.document();
    let el = d.create_element("p");
    d.append_child(root, el);
    let t = d.create_text("x");
    d.append_child(el, t);
    let b = d.ensure_pseudo(el, Pseudo::Before);
    let a = d.ensure_pseudo(el, Pseudo::After);
    assert_eq!(d.ensure_pseudo(el, Pseudo::Before), b, "made once");
    assert!(d.is_pseudo(b) && !d.is_pseudo(el));
    assert_eq!(d.parent(b), Some(el));
    assert_eq!(d.children(el).collect::<Vec<_>>(), vec![t]);
    assert_eq!(d.box_children(el).collect::<Vec<_>>(), vec![b, t, a]);
    assert_eq!(d.box_children_rev(el).collect::<Vec<_>>(), vec![a, t, b]);
    assert!(d.descendants(el).iter().all(|&n| n == t));
    assert!(d.set_pseudo_text(b, "<<"));
    assert!(!d.set_pseudo_text(b, "<<"), "unchanged");
    assert!(d.set_pseudo_text(b, ">"));
    assert_eq!(d.text_content(b), ">");
    assert_eq!(d.text_content(el), "x");

    d.remove_pseudo(el, Pseudo::Before);
    assert!(d.get(b).is_none());
    assert_eq!(d.pseudo(el, Pseudo::Before), None);
    assert_eq!(d.box_children(el).collect::<Vec<_>>(), vec![t, a]);
    assert_eq!(d.first_child(el), Some(t), "the child list is untouched");
    d.remove(el);
    assert!(d.get(a).is_none(), "freed with its owner");
    assert!(!d.has_pseudos());
}

/// ADR-0129: document order past the inline capacity of the path
/// buffers (deeper than 8).
#[test]
fn document_order_in_a_deep_tree() {
    let mut d = Dom::new();
    let root = d.document();
    let mut parent = root;
    let mut chain = Vec::new();
    for _ in 0..40 {
        let e = d.create_element("div");
        d.append_child(parent, e);
        chain.push(e);
        parent = e;
    }
    let side = d.create_element("p");
    d.append_child(chain[20], side);
    use std::cmp::Ordering::*;
    assert_eq!(
        d.cmp_document_order(chain[5], chain[39]),
        Less,
        "ancestor first"
    );
    assert_eq!(d.cmp_document_order(chain[39], chain[5]), Greater);
    // chain[21] comes before its later sibling `side` under chain[20]
    assert_eq!(d.cmp_document_order(chain[39], side), Less);
    assert_eq!(d.cmp_document_order(side, chain[30]), Greater);
}

/// ADR-0131: one attribute stays inline; more spill and keep author
/// order; removing back to one keeps working.
#[test]
fn attributes_inline_one_then_spill_in_order() {
    let mut d = Dom::new();
    let e = d.create_element("div");
    d.set_attribute(e, "class", "a");
    assert!(!d.nodes[e].as_element().unwrap().attributes.spilled());
    d.set_attribute(e, "id", "x");
    d.set_attribute(e, "title", "t");
    let names = |d: &Dom| {
        d.nodes[e]
            .as_element()
            .unwrap()
            .attributes
            .iter()
            .map(|(k, _)| k.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&d), ["class", "id", "title"]);
    d.remove_attribute(e, "class");
    d.set_attribute(e, "id", "y");
    assert_eq!(names(&d), ["id", "title"]);
    assert_eq!(d.get_attribute(e, "id"), Some("y"));
}

#[test]
fn build_and_traverse() {
    let mut d = Dom::new();
    let root = d.document();
    let html = d.create_element("html");
    let body = d.create_element("body");
    let p = d.create_element("p");
    let t = d.create_text("hi");
    d.append_child(root, html);
    d.append_child(html, body);
    d.append_child(body, p);
    d.append_child(p, t);

    assert_eq!(d.text_content(root), "hi");
    assert_eq!(d.children(body).count(), 1);
    assert_eq!(d.ancestors(p).count(), 3); // body, html, document
    assert!(d.node(p).flags.contains(NodeFlags::IN_DOCUMENT));
}

#[test]
fn detach_and_remove() {
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    let b = d.create_element("b");
    d.append_child(root, a);
    d.append_child(a, b);
    assert!(d.node(b).flags.contains(NodeFlags::IN_DOCUMENT));
    d.detach(a);
    assert!(!d.node(b).flags.contains(NodeFlags::IN_DOCUMENT));
    let n = d.len();
    d.remove(a); // frees a + b
    assert_eq!(d.len(), n - 2);
}

#[test]
fn attributes_and_classes() {
    let mut d = Dom::new();
    let e = d.create_element("div");
    d.set_attribute(e, "class", "x y");
    d.set_attribute(e, "id", "main");
    let el = d.node(e).as_element().unwrap();
    assert_eq!(el.id.as_deref(), Some("main"));
    assert_eq!(el.classes.as_slice(), &["x".to_string(), "y".to_string()]);
    d.remove_attribute(e, "class");
    assert!(d.node(e).as_element().unwrap().classes.is_empty());
}

#[test]
fn insert_before_ordering() {
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    let b = d.create_element("b");
    let c = d.create_element("c");
    d.append_child(root, a);
    d.append_child(root, c);
    d.insert_before(root, b, Some(c));
    let order: Vec<_> = d
        .children(root)
        .map(|n| d.node(n).as_element().unwrap().name.clone())
        .collect();
    assert_eq!(order, vec!["a", "b", "c"]);
}

/// ADR-0142: remembered sibling positions follow every change to the
/// child list, text nodes skipped, `of-type` counting its own kind.
#[test]
fn sibling_positions_are_remembered_and_follow_changes() {
    let mut d = Dom::new();
    let root = d.document();
    let ul = d.create_element("ul");
    d.append_child(root, ul);
    let mut kids = vec![];
    for i in 0..6 {
        let tag = if i % 3 == 2 { "p" } else { "li" };
        let e = d.create_element(tag);
        d.append_child(ul, e);
        let t = d.create_text(" ");
        d.append_child(ul, t);
        kids.push(e);
    }
    // li li p li li p
    let idx = |d: &Dom| kids.iter().map(|&k| d.element_index(k)).collect::<Vec<_>>();
    let typ = |d: &Dom| {
        kids.iter()
            .map(|&k| d.element_type_index(k))
            .collect::<Vec<_>>()
    };
    // asked from the end first: one walk, then all remembered
    assert_eq!(d.element_index(kids[5]), 6);
    assert_eq!(idx(&d), [1, 2, 3, 4, 5, 6]);
    assert_eq!(typ(&d), [1, 2, 1, 3, 4, 2]);
    assert_eq!(d.element_sibling_count(kids[0]), 6);
    assert_eq!(d.same_type_count(kids[0]), 4);
    assert_eq!(d.same_type_count(kids[2]), 2);
    // a removal and an insertion renumber
    d.remove(kids[1]);
    let fresh = d.create_element("p");
    d.insert_before(ul, fresh, Some(kids[0]));
    assert_eq!(d.element_index(fresh), 1);
    assert_eq!(d.element_index(kids[0]), 2);
    assert_eq!(d.element_index(kids[5]), 6);
    assert_eq!(d.element_type_index(kids[5]), 3);
    assert_eq!(d.element_sibling_count(kids[0]), 6);
    assert_eq!(d.same_type_count(kids[0]), 3);
}

/// A long sibling list (past the short walk): positions come from the
/// remembered ones, asked in any order, and agree with counting; a
/// removal and an insertion in the middle renumber the rest.
#[test]
fn positions_in_a_long_sibling_list() {
    let mut d = Dom::new();
    let root = d.document();
    let ul = d.create_element("ul");
    d.append_child(root, ul);
    let mut kids = vec![];
    for i in 0..60 {
        let e = d.create_element(if i % 4 == 3 { "p" } else { "li" });
        d.append_child(ul, e);
        kids.push(e);
    }
    let check = |d: &Dom, kids: &[NodeId], order: &mut dyn Iterator<Item = usize>| {
        for i in order {
            let k = kids[i];
            let name = |n: NodeId| d.node(n).as_element().unwrap().name.to_string();
            let same = kids[..=i].iter().filter(|&&x| name(x) == name(k)).count();
            assert_eq!(d.element_index(k), i as u32 + 1, "index of {i}");
            assert_eq!(d.element_type_index(k), same as u32, "type index of {i}");
        }
    };
    // the middle first, then from the end, then from the start
    check(&d, &kids, &mut [30, 45, 20].into_iter());
    check(&d, &kids, &mut (0..60).rev());
    check(&d, &kids, &mut (0..60));
    assert_eq!(d.element_sibling_count(kids[59]), 60);
    assert_eq!(d.same_type_count(kids[3]), 15);
    d.remove(kids[25]);
    kids.remove(25);
    let fresh = d.create_element("p");
    d.insert_before(ul, fresh, Some(kids[40]));
    kids.insert(40, fresh);
    check(&d, &kids, &mut (0..60).rev());
    assert_eq!(d.same_type_count(fresh), 16);
}

#[test]
fn selector_matching_via_cursor() {
    use rwg_css::selector::{matches, parse_selector_list};
    let mut d = Dom::new();
    let root = d.document();
    let ul = d.create_element("ul");
    d.append_child(root, ul);
    let mut lis = vec![];
    for i in 0..3 {
        let li = d.create_element("li");
        if i == 1 {
            d.set_attribute(li, "class", "sel");
        }
        d.append_child(ul, li);
        lis.push(li);
    }
    let sel = parse_selector_list("ul > li.sel").unwrap();
    assert!(matches(&sel.0[0], d.cursor(lis[1])));
    assert!(!matches(&sel.0[0], d.cursor(lis[0])));

    let nth = parse_selector_list("li:nth-child(2)").unwrap();
    assert!(matches(&nth.0[0], d.cursor(lis[1])));

    let first = parse_selector_list("li:first-child").unwrap();
    assert!(matches(&first.0[0], d.cursor(lis[0])));
}

/// ADR-0137: value attribute selectors read the DOM's text through
/// `attr_matches`, with every operator and the `i` flag.
#[test]
fn attribute_values_match_via_cursor() {
    use rwg_css::selector::{matches, parse_selector_list};
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    d.append_child(root, a);
    d.set_attribute(a, "href", "https://Example.com/path");
    d.set_attribute(a, "rel", "noopener noreferrer");
    d.set_attribute(a, "lang", "en-GB");
    let m = |s: &str| matches(&parse_selector_list(s).unwrap().0[0], d.cursor(a));
    for yes in [
        "[rel~=noreferrer]",
        "[lang|=en]",
        "[href^=https]",
        "[href$=path]",
        "[href*=Example]",
        "[href*=example i]",
        "[lang=EN-gb i]",
    ] {
        assert!(m(yes), "{yes}");
    }
    for no in [
        "[rel~=noop]",
        "[lang|=e]",
        "[href*=example]",
        "[lang=en]",
        "[title=x]",
        "[title^=x]",
    ] {
        assert!(!m(no), "{no}");
    }
}

#[test]
fn states_drive_restyle() {
    let mut d = Dom::new();
    let e = d.create_element("button");
    d.clear_flags(e, NodeFlags::all());
    d.set_state(e, StateKind::Hover, true);
    assert!(d.has_state(e, StateKind::Hover));
    assert!(d.node(e).flags.contains(NodeFlags::RESTYLE_SUBTREE));
    d.set_state(e, State::custom("custom-thing"), true);
    assert!(d.has_state(e, State::custom("custom-thing")));
}

#[test]
fn node_accessors() {
    let mut d = Dom::new();
    let e = d.create_element("p");
    d.set_attribute(e, "data-k", "v");
    let t = d.create_text("hi");
    let c = d.create_comment("note");

    assert!(d.node(e).is_element());
    assert!(!d.node(e).is_text());
    assert_eq!(d.node(e).as_element().unwrap().attr("data-k"), Some("v"));
    assert_eq!(d.node(e).as_element().unwrap().attr("missing"), None);
    assert_eq!(d.node(e).node_type(), 1);
    assert!(d.node(e).text().is_none());

    assert!(d.node(t).is_text());
    assert_eq!(d.node(t).text(), Some("hi"));
    assert_eq!(d.node(t).node_type(), 3);
    assert!(d.node(t).as_element().is_none());

    assert_eq!(d.node(c).node_type(), 8);

    d.node_mut(e).as_element_mut().unwrap().name = Yarn::from_static("span");
    assert!(d.node(e).as_element().unwrap().name == "span");
}

#[test]
fn dom_get_len_and_missing() {
    let mut d = Dom::new();
    let n0 = d.len();
    let e = d.create_element("div");
    assert_eq!(d.len(), n0 + 1);
    assert!(!d.is_empty());
    assert!(d.get(e).is_some());
    assert!(d.get_mut(e).is_some());
    d.remove(e);
    assert!(d.get(e).is_none());
    assert!(d.get_mut(e).is_none());
}

#[test]
fn get_set_remove_attribute_and_state_off() {
    let mut d = Dom::new();
    let e = d.create_element("input");
    d.set_attribute(e, "type", "checkbox");
    assert_eq!(d.get_attribute(e, "type"), Some("checkbox"));
    assert_eq!(d.get_attribute(e, "value"), None);
    d.set_attribute(e, "type", "radio"); // overwrite in place
    assert_eq!(d.get_attribute(e, "type"), Some("radio"));
    d.remove_attribute(e, "type");
    assert_eq!(d.get_attribute(e, "type"), None);

    d.set_state(e, StateKind::Checked, true);
    assert!(d.has_state(e, StateKind::Checked));
    d.set_state(e, StateKind::Checked, false);
    assert!(!d.has_state(e, StateKind::Checked));
    d.set_state(e, State::custom("weird"), true);
    assert!(d.has_state(e, State::custom("weird")));
    d.set_state(e, State::custom("weird"), false);
    assert!(!d.has_state(e, State::custom("weird")));
}

#[test]
fn navigation_helpers() {
    let mut d = Dom::new();
    let root = d.document();
    let ul = d.create_element("ul");
    d.append_child(root, ul);
    let txt = d.create_text(" ");
    d.append_child(ul, txt);
    let mut lis = vec![];
    for _ in 0..3 {
        let li = d.create_element("li");
        d.append_child(ul, li);
        lis.push(li);
    }
    assert_eq!(d.first_child(ul), Some(txt));
    assert_eq!(d.next_sibling(txt), Some(lis[0]));
    assert_eq!(d.child_elements(ul).count(), 3);
    assert_eq!(d.children_rev(ul).next(), Some(lis[2]));
    assert_eq!(d.descendants(root).len(), 5); // ul, text, li, li, li
    assert_eq!(d.prev_element_sibling(lis[1]), Some(lis[0]));
    assert_eq!(d.prev_element_sibling(lis[0]), None);
    assert_eq!(d.element_index(lis[2]), 3);
    assert_eq!(d.element_sibling_count(lis[0]), 3);

    d.clear_children(ul);
    assert_eq!(d.children(ul).count(), 0);
}

#[test]
fn text_content_flattens_descendants_and_skips_br() {
    let mut d = Dom::new();
    let p = d.create_element("p");
    let a = d.create_text("a");
    let br = d.create_element("br");
    let b = d.create_text("b");
    d.append_child(p, a);
    d.append_child(p, br);
    d.append_child(p, b);
    // <br> contributes no text; the inline formatting context (rwg-layout)
    // is what turns it into a line break now, not a sentinel char here.
    assert_eq!(d.text_content(p), "ab");
}

#[test]
fn inner_and_outer_html_serialize_and_round_trip() {
    let mut d = Dom::new();
    let src = "<div id=root class=\"a b\">\
               <p>x &amp; <b>y</b><br>z</p>\
               <img src=\"p.png\" alt=\"a &quot;q&quot;\">\
               <span data-k=\"1&2\">&lt;ok&gt;</span></div>";
    let doc = crate::html::parse_document(&mut d, src);
    let body = crate::html::body_of(&d, doc);
    let root = d.child_elements(body).next().unwrap();

    let inner = d.inner_html(root);
    assert_eq!(
        inner,
        "<p>x &amp; <b>y</b><br>z</p>\
         <img src=\"p.png\" alt=\"a &quot;q&quot;\">\
         <span data-k=\"1&amp;2\">&lt;ok&gt;</span>"
    );
    assert_eq!(
        d.outer_html(root),
        format!("<div id=\"root\" class=\"a b\">{inner}</div>")
    );

    // round trip: re-parse the serialized inner and it serializes identically
    let frag = crate::html::parse_fragment(&mut d, &inner, None);
    assert_eq!(d.inner_html(frag), inner);

    // the serializer emits comments too:
    let cm = d.create_comment(" hi ");
    d.append_child(root, cm);
    assert!(d.inner_html(root).ends_with("&lt;ok&gt;</span><!-- hi -->"));
}

#[test]
fn inner_html_keeps_raw_text_verbatim_and_is_stale_safe() {
    let mut d = Dom::new();
    let doc = crate::html::parse_document(
        &mut d,
        "<div id=w><style>a > b { color: red }</style><script>if (1 < 2) x();</script></div>",
    );
    let body = crate::html::body_of(&d, doc);
    let w = d.child_elements(body).next().unwrap();
    assert_eq!(
        d.inner_html(w),
        "<style>a > b { color: red }</style><script>if (1 < 2) x();</script>"
    );
    d.remove(w);
    assert_eq!(d.inner_html(w), ""); // freed key
}

#[test]
fn mark_helpers_and_flag_clear() {
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    let b = d.create_element("b");
    d.append_child(root, a);
    d.append_child(a, b);
    d.clear_flags(a, NodeFlags::all());
    d.clear_flags(b, NodeFlags::all());

    d.mark_restyle_subtree(b);
    assert!(d.node(b).flags.contains(NodeFlags::RESTYLE_SUBTREE));
    d.mark_repaint(b);
    assert!(d.node(b).flags.contains(NodeFlags::REPAINT));
    d.mark_relayout(b);
    // relayout walks up to ancestors
    assert!(d.node(b).flags.contains(NodeFlags::RELAYOUT));
    assert!(d.node(a).flags.contains(NodeFlags::RELAYOUT));
    d.clear_flags(a, NodeFlags::RELAYOUT);
    assert!(!d.node(a).flags.contains(NodeFlags::RELAYOUT));
}

#[test]
fn cmp_document_order_is_pre_order() {
    use std::cmp::Ordering::*;
    let mut d = Dom::new();
    let root = d.document();
    let [a, a1, a2, b] = ["a", "a1", "a2", "b"].map(|t| d.create_element(t));
    d.append_child(root, a);
    d.append_child(a, a1);
    d.append_child(a, a2);
    d.append_child(root, b);
    let mut v = vec![b, a2, root, a1, a];
    v.sort_by(|&x, &y| d.cmp_document_order(x, y));
    assert_eq!(v, [root, a, a1, a2, b]);
    assert_eq!(d.cmp_document_order(a2, a1), Greater);
    let loose = d.create_element("x");
    assert_eq!(d.cmp_document_order(loose, a), Equal);
}

#[test]
fn dirty_nodes_records_each_clean_to_dirty_transition_once() {
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    let b = d.create_element("b");
    d.append_child(root, a);
    d.append_child(a, b);
    d.clear_dirty_in_document();
    assert!(d.dirty_nodes().is_empty());

    d.mark_restyle_subtree(b);
    d.mark_repaint(b); // already dirty: not recorded again
    d.mark_relayout(b); // walks up: `a` and the document become dirty
    assert_eq!(d.dirty_nodes(), [b, a, root]);

    // a detached dirty node survives the clear, the in-document ones don't
    let loose = d.create_element("c");
    d.mark_restyle_subtree(loose);
    d.clear_dirty_in_document();
    assert_eq!(d.dirty_nodes(), [loose]);
    assert!(!d.node(b).flags.intersects(DIRTY_FLAGS));
    assert!(d.node(loose).flags.contains(NodeFlags::RESTYLE_SUBTREE));
    // attached later, it is still recorded and gets cleared
    d.append_child(root, loose);
    d.clear_dirty_in_document();
    assert!(d.dirty_nodes().is_empty());
    assert!(!d.node(loose).flags.intersects(DIRTY_FLAGS));
    // freed nodes are dropped
    let gone = d.create_element("g");
    d.mark_repaint(gone);
    d.remove(gone);
    d.clear_dirty_in_document();
    assert!(d.dirty_nodes().is_empty());
}

#[test]
fn cursor_and_fragment() {
    let mut d = Dom::new();
    let frag = d.create_fragment();
    let e = d.create_element("div");
    d.append_child(frag, e);
    // a fragment child is not IN_DOCUMENT
    assert!(!d.node(e).flags.contains(NodeFlags::IN_DOCUMENT));
    let cur = d.cursor(e);
    assert_eq!(cur.id(), e);
    assert!(cur.element().is_some());
    assert!(cur.node().is_element());
}

#[test]
fn element_by_id_finds_first_in_document_order_case_sensitive() {
    let mut d = Dom::new();
    let root = d.create_element("div");
    d.append_child(d.document(), root);
    let a = d.create_element("span");
    d.set_attribute(a, "id", "x");
    d.append_child(root, a);
    let b = d.create_element("span");
    d.set_attribute(b, "id", "x"); // duplicate - first one wins
    d.append_child(root, b);
    let c = d.create_element("span");
    d.set_attribute(c, "id", "Y");
    d.append_child(root, c);

    assert_eq!(d.element_by_id("x"), Some(a));
    assert_eq!(d.element_by_id("Y"), Some(c));
    assert_eq!(d.element_by_id("y"), None); // case-sensitive
    assert_eq!(d.element_by_id("missing"), None);
    // detached subtree isn't reached
    let orphan = d.create_element("i");
    d.set_attribute(orphan, "id", "z");
    assert_eq!(d.element_by_id("z"), None);
}

#[test]
fn recompute_id_class_on_attr_change() {
    let mut d = Dom::new();
    let e = d.create_element("div");
    d.set_attribute(e, "id", "first");
    d.set_attribute(e, "class", "  a   b c ");
    {
        let el = d.node(e).as_element().unwrap();
        assert!(el.id.as_deref() == Some("first"));
        assert_eq!(el.classes.len(), 3);
    }
    // changing the attrs re-derives id / classes
    d.set_attribute(e, "id", "second");
    d.remove_attribute(e, "class");
    let el = d.node(e).as_element().unwrap();
    assert!(el.id.as_deref() == Some("second"));
    assert!(el.classes.is_empty());
}

#[test]
fn read_accessors_are_stale_key_safe() {
    let mut d = Dom::new();
    let root = d.document();
    let p = d.create_element("div");
    let c = d.create_element("span");
    d.append_child(root, p);
    d.append_child(p, c);
    d.set_attribute(c, "id", "gone");
    d.remove(p); // frees p and c

    // every JS-reachable read on a freed key answers "absent", not panic
    assert_eq!(d.get_attribute(c, "id"), None);
    assert_eq!(d.parent(c), None);
    assert_eq!(d.first_child(p), None);
    assert_eq!(d.children(p).count(), 0);
    assert_eq!(d.children_rev(p).count(), 0);
    assert!(!d.has_state(c, StateKind::Checked));
    assert_eq!(d.text_content(p), "");
}

#[test]
fn id_class_change_restyles_the_parent_subtree_plain_attr_only_self() {
    let mut d = Dom::new();
    let root = d.document();
    let p = d.create_element("div");
    let a = d.create_element("span");
    let b = d.create_element("span");
    d.append_child(root, p);
    d.append_child(p, a);
    d.append_child(p, b);
    d.clear_flags(p, NodeFlags::all());
    d.clear_flags(a, NodeFlags::all());
    d.clear_flags(b, NodeFlags::all());

    // a plain attr only restyles the element's own subtree
    d.set_attribute(a, "data-x", "1");
    assert!(d.node(a).flags.contains(NodeFlags::RESTYLE_SUBTREE));
    assert!(!d.node(p).flags.contains(NodeFlags::RESTYLE_SUBTREE));

    d.clear_flags(a, NodeFlags::all());
    // a class change restyles the parent's subtree (sibling combinators)
    d.set_attribute(a, "class", "sel");
    assert!(d.node(p).flags.contains(NodeFlags::RESTYLE_SUBTREE));

    d.clear_flags(p, NodeFlags::all());
    d.remove_attribute(a, "class");
    assert!(d.node(p).flags.contains(NodeFlags::RESTYLE_SUBTREE));
}

#[test]
fn element_cursor_implements_element_ref() {
    use rwg_css::ElementRef;
    let mut d = Dom::new();
    let root = d.document();
    let ul = d.create_element("ul");
    d.append_child(root, ul);
    let a = d.create_element("li");
    let txt = d.create_text("between"); // a non-element sibling
    let b = d.create_element("li");
    d.set_attribute(b, "class", "sel");
    d.set_attribute(b, "data-x", "y");
    d.append_child(ul, a);
    d.append_child(ul, txt);
    d.append_child(ul, b);
    d.set_state(b, StateKind::Checked, true);

    let cb = d.cursor(b);
    assert!(cb.has_local_name("li"));
    assert!(cb.has_class("sel"));
    assert_eq!(cb.attr("data-x").as_deref(), Some("y"));
    assert!(cb.has_attr("data-x"));
    assert!(cb.has_state(&State::Known(StateKind::Checked)));
    assert!(!cb.is_root());
    // prev element sibling skips the text node
    assert!(cb.prev_sibling_element().is_some());
    assert_eq!(cb.parent().map(|p| p.has_local_name("ul")), Some(true));
    assert_eq!(cb.nth_child_index(), 2); // element index, text not counted
    assert_eq!(cb.sibling_element_count(), 2);
    // the `ul` has no element parent -> it is the root element
    assert!(d.cursor(ul).is_root());
}

#[test]
fn remove_frees_the_whole_subtree() {
    let mut d = Dom::new();
    let root = d.document();
    let a = d.create_element("a");
    d.append_child(root, a);
    for _ in 0..3 {
        let c = d.create_element("c");
        d.append_child(a, c);
        let gc = d.create_element("g");
        d.append_child(c, gc);
    }
    let before = d.len();
    d.remove(a); // a + 3 c + 3 g = 7
    assert_eq!(d.len(), before - 7);
    assert!(d.get(a).is_none());
}

#[test]
fn membership_walk_stays_inside_branch_and_counts_only_live_titles() {
    let mut dom = Dom::new();
    let parent = dom.create_element("div");
    let other = dom.create_element("title");
    let child = dom.create_element("span");
    let title = dom.create_element("title");
    dom.append_child(child, title);
    dom.append_child(parent, child);
    dom.append_child(dom.document(), other);
    let initial = dom.title_epoch();
    dom.insert_before(dom.document(), parent, Some(other));
    assert_eq!(dom.title_epoch(), initial + 1);
    dom.detach(parent);
    assert_eq!(dom.title_epoch(), initial + 2);
    assert!(!dom.node(title).flags.contains(NodeFlags::IN_DOCUMENT));
    assert!(dom.node(other).flags.contains(NodeFlags::IN_DOCUMENT));
    dom.append_child(dom.document(), parent);
    dom.remove(parent);
    assert_eq!(dom.title_epoch(), initial + 4);
    assert!(dom.get(title).is_none());
    let fragment = dom.create_element("div");
    let detached = dom.create_element("title");
    dom.append_child(fragment, detached);
    dom.remove(fragment);
    assert_eq!(dom.title_epoch(), initial + 4);
}
