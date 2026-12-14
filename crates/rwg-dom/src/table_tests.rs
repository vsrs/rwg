use super::*;

#[test]
fn cell_fragments_use_their_table_context() {
    let mut dom = Dom::new();
    for context in ["template", "tbody", "thead", "table"] {
        let fragment = html::parse_fragment(&mut dom, "<td>A</td><td>B</td>", Some(context));
        let row = dom.child_elements(fragment).next().unwrap();
        assert_eq!(dom.node(row).as_element().unwrap().name, "tr");
        assert_eq!(dom.child_elements(row).count(), 2);
        dom.remove(fragment);
    }
}

#[test]
fn templates_are_inert_recursive_owned_fragments() {
    let mut dom = Dom::new();
    let root = html::parse_document(
        &mut dom,
        "<template id=t><td><template id=n><input></template>A</td></template>",
    );
    let template = dom.element_by_id("t").unwrap();
    assert!(dom.element_by_id("n").is_none());
    let content = dom.template_content(template).unwrap();
    assert_eq!(dom.child_elements(content).count(), 1);
    assert_eq!(
        dom.node(dom.child_elements(content).next().unwrap())
            .as_element()
            .unwrap()
            .name,
        "tr"
    );
    assert!(
        !dom.descendants_iter(root)
            .any(|n| dom.node(n).as_element().is_some_and(|e| e.name == "input"))
    );
    let copy = dom.clone_subtree(template).unwrap();
    assert_eq!(dom.outer_html(copy), dom.outer_html(template));
    let before = dom.len();
    dom.remove(template);
    assert!(dom.get(content).is_none());
    assert!(dom.len() + 5 < before);
}
