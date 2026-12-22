//! Native table geometry and DOM semantics without the script feature.

use super::*;
use rwg_layout::CrudeText;

fn table(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 300.0));
    doc.load_html(&format!("<style>body{{margin:0}} table{{width:300px}} th,td{{padding:0;line-height:20px}}</style>{html}"));
    doc.pump(&mut CrudeText);
    doc
}

#[test]
fn sticky_columns_and_header_survive_scroll_in_both_axes() {
    let rows = (0..20)
        .map(|i| format!("<tr><td id=c{i}>Item</td><td>Middle</td><td>Last</td></tr>"))
        .collect::<String>();
    for tracks in [
        "",
        "grid-template-columns:90px auto 90px",
        "grid-template-columns:90px 180px 90px",
        "grid-template-columns:1fr 2fr 1fr",
    ] {
        let mut doc = table(&format!(
            "<style>#s{{width:200px;height:80px;overflow:auto}}table{{width:360px;{tracks}}}thead{{position:sticky;top:0;z-index:3}} th:first-child,td:first-child{{position:sticky;left:0;z-index:1;background:white}}</style><div id=s><table><thead><tr><th id=corner>Item</th><th id=head>Column</th><th>End</th></tr></thead><tbody>{rows}</tbody></table></div>"
        ));
        let rect = |d: &Document, q: &str| d.viewport_rect_of(d.query(q).unwrap()).unwrap();
        let corner = rect(&doc, "#corner");
        let body = rect(&doc, "#c3");
        let head = rect(&doc, "#head");
        doc.scroll_to(doc.query("#s").unwrap(), 60., 40., false);
        doc.pump(&mut CrudeText);
        assert_eq!(rect(&doc, "#corner"), corner, "{tracks}");
        let after = rect(&doc, "#c3");
        assert_eq!((after.x, after.y), (body.x, body.y - 40.), "{tracks}");
        assert_eq!(rect(&doc, "#head").x, head.x - 60.);
        assert_eq!(rect(&doc, "#head").y, head.y);
        assert_eq!(doc.hit_test(corner.center()), doc.query("#corner"));
        assert_eq!(doc.hit_test(after.center()), doc.query("#c3"));
    }
}

#[test]
fn auto_and_fixed_columns_match_explicit_grid_rows() {
    for tracks in [
        "",
        "grid-template-columns:64px auto",
        "grid-template-columns:64px 108px",
    ] {
        for width in [155, 220, 410] {
            let markup = format!(
                "<style>table{{width:{width}px;{tracks}}} td,th{{border:1px solid red;padding:2px 4px}}</style><table><thead><tr><th>Name</th><th>Data</th></tr></thead><tbody><tr><td>A</td><td>Longer text that can wrap to the next line</td></tr><tr><td>Last</td><td>Some text</td></tr></tbody></table>"
            );
            let direct = table(&markup);
            let grid = table(&markup.replace(
                "<table>",
                "<table style='grid-template-rows:auto auto auto'>",
            ));
            for selector in ["table", "thead", "tbody", "tr", "th", "td"] {
                let boxes = |d: &Document| {
                    d.query_all(selector)
                        .iter()
                        .map(|&n| d.box_of(n).unwrap())
                        .collect::<Vec<_>>()
                };
                assert_eq!(
                    boxes(&direct),
                    boxes(&grid),
                    "{selector} at {width} {tracks}"
                );
            }
        }
    }
}

#[test]
fn shared_columns_and_multirow_headers_preserve_real_boxes() {
    let doc = table(
        "<table id=t><thead id=h><tr><th id=a rowspan=2>ID</th><th id=b colspan=2>Name</th></tr><tr><th id=c>First</th><th id=d>Last</th></tr></thead><tbody id=body><tr id=r><td id=e>1</td><td id=f>A</td><td id=g>B</td></tr></tbody></table>",
    );
    let rect = |s: &str| doc.box_of(doc.query(s).unwrap()).unwrap();
    assert_eq!(rect("#a").x, rect("#e").x);
    assert_eq!(rect("#c").x, rect("#f").x);
    assert_eq!(rect("#d").x, rect("#g").x);
    assert_eq!(rect("#b").w, rect("#c").w + rect("#d").w);
    assert_eq!(rect("#a").h, rect("#h").h);
    assert!(rect("#body").y >= rect("#h").bottom());
    assert_eq!(rect("#r"), rect("#body"));
    assert_eq!(
        doc.hit_test(rect("#f").center()),
        Some(doc.query("#f").unwrap())
    );
}

#[test]
fn direct_cells_are_wrapped_before_css_matching() {
    let doc = table(
        "<table><thead><th>Title</th></thead><tbody><td id=a>A</td><td id=b>B</td></tbody></table>",
    );
    assert_eq!(doc.query_all("thead > tr > th").len(), 1);
    assert_eq!(doc.query_all("tbody > tr > td").len(), 2);
}

#[test]
fn rowspans_stop_at_group_boundaries_and_zero_reaches_group_end() {
    let doc = table(
        "<table id=t><tbody><tr><td id=a rowspan=0>A</td><td>B</td></tr><tr><td id=b>C</td></tr></tbody><tbody><tr><td id=c>D</td><td>E</td></tr></tbody></table>",
    );
    let d = doc.inner.borrow();
    let plan = rwg_layout::table::Topology::new(&d.dom, doc.query("#t").unwrap(), |n| {
        d.styles[&n].display
    });
    let cell = |s: &str| {
        plan.cells
            .iter()
            .find(|c| c.node == doc.query(s).unwrap())
            .unwrap()
    };
    assert_eq!(cell("#a").rows, 2);
    assert_eq!(cell("#b").column, 1);
    assert_eq!(cell("#c").column, 0);
}

#[test]
fn col_widths_and_nested_table_coordinates_are_shared() {
    let doc = table(
        "<table><colgroup><col style='width:80px'><col></colgroup><tbody><tr><td id=a>A</td><td><table style='width:100px'><tr><td id=n>N</td></tr></table></td></tr><tr><td id=b>B</td><td>C</td></tr></tbody></table>",
    );
    let a = doc.box_of(doc.query("#a").unwrap()).unwrap();
    let b = doc.box_of(doc.query("#b").unwrap()).unwrap();
    let n = doc.box_of(doc.query("#n").unwrap()).unwrap();
    assert_eq!(a.w, 80.0);
    assert_eq!(b.w, 80.0);
    assert!(n.x >= a.right());
}

#[test]
fn hidden_cells_and_author_display_overrides_are_respected() {
    let doc = table(
        "<style>#gone{display:none} #plain{display:block}</style><table id=t><tr><td id=gone>X</td><td id=live>Y</td></tr></table><table id=plain><tr><td>Z</td></tr></table>",
    );
    assert!(doc.box_of(doc.query("#gone").unwrap()).is_none());
    assert_eq!(
        doc.computed_value(doc.query("#t").unwrap(), "display")
            .as_deref(),
        Some("table")
    );
    assert_eq!(
        doc.computed_value(doc.query("#plain").unwrap(), "display")
            .as_deref(),
        Some("block")
    );
    assert_eq!(doc.box_of(doc.query("#live").unwrap()).unwrap().x, 0.0);
}

#[test]
fn template_content_is_inert_and_can_be_cloned_without_parsing() {
    let mut doc = table(
        "<template id=recipe><td field=value><input value=original></td></template><table><tbody id=rows></tbody></table>",
    );
    assert!(doc.query("template input").is_none());
    let template = doc.query("#recipe").unwrap();
    let content = doc.dom().template_content(template).unwrap();
    assert!(doc.dom().inner_html(template).contains("<tr>"));
    let count = doc.dom().len();
    {
        let mut d = doc.inner.borrow_mut();
        let row = d.dom.child_elements(content).next().unwrap();
        let copy = d.dom.clone_subtree(row).unwrap();
        let body = d.dom.element_by_id("rows").unwrap();
        d.el_append_child(body, copy);
    }
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query_all("tbody > tr input").len(), 1);
    assert!(doc.dom().len() > count);
    let mut d = doc.inner.borrow_mut();
    d.dom.remove(template);
    assert!(d.dom.get(content).is_none());
}

#[cfg(feature = "a11y")]
#[test]
fn accessibility_rejects_missing_dom_columns_without_changing_selection() {
    use crate::table::AccessibilityTableAction as Action;
    let mut doc = table(
        "<table id=t selection=multiple><tbody><tr id=a><td>A</td></tr><tr id=b><td>B</td></tr></tbody></table>",
    );
    let table = doc.query("#t").unwrap();
    let request = |doc: &mut Document, row, column, action| {
        let tree = doc.accessibility_tree(1.0);
        let generation = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == accesskit::Role::Table)
            .unwrap()
            .1
            .class_name()
            .unwrap();
        doc.accessibility_table_request(table, generation, row, column, action)
    };
    assert!(request(&mut doc, 0, 0, Action::Add));
    doc.pump(&mut CrudeText);
    assert!(!request(&mut doc, 1, 1, Action::Select));
    assert!(!request(&mut doc, 0, u64::MAX, Action::Remove));
    doc.pump(&mut CrudeText);
    assert_eq!(
        doc.query_all("tr[aria-selected='true']"),
        [doc.query("#a").unwrap()]
    );
    assert!(request(&mut doc, 0, 0, Action::Remove));
    doc.pump(&mut CrudeText);
    assert!(doc.query("tr[aria-selected='true']").is_none());
}

#[cfg(feature = "a11y")]
#[test]
fn accessibility_publishes_real_cells_but_not_template_fields() {
    let doc = table(
        "<template><td>SECRET</td></template><table><thead><th>Title</th></thead><tbody><td>Value</td></tbody></table>",
    );
    let tree = doc.accessibility_tree(1.0);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == accesskit::Role::Table)
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == accesskit::Role::ColumnHeader)
    );
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.role() == accesskit::Role::Cell)
    );
    assert!(
        !tree
            .nodes
            .iter()
            .any(|(_, n)| n.value().is_some_and(|s| s.contains("SECRET")))
    );
}

#[cfg(feature = "script")]
#[test]
fn inert_templates_do_not_execute_scripts_or_apply_styles() {
    let doc = table(
        "<div id=live>visible</div><template><script>document.querySelector('#live').textContent='executed';</script><style>#live{display:none}</style><img src='app://template-only.png'></template>",
    );
    let live = doc.query("#live").unwrap();
    assert_eq!(doc.dom().text_content(live), "visible");
    assert!(doc.box_of(live).is_some());
    assert!(doc.query("img").is_none());
}

#[test]
fn sticky_multirow_header_is_optional_and_uses_ordinary_css() {
    let mut doc = table(
        "<style>#s{height:60px;overflow:auto} thead{position:sticky;top:0}</style><div id=s><table><thead id=h><tr><th>A</th></tr><tr><th>B</th></tr></thead><tbody><tr style='height:200px'><td>C</td></tr></tbody></table></div>",
    );
    let header = doc.query("#h").unwrap();
    let scroller = doc.query("#s").unwrap();
    let before = doc.viewport_rect_of(header).unwrap();
    doc.scroll_to(scroller, 0.0, 40.0, false);
    doc.pump(&mut CrudeText);
    assert_eq!(doc.viewport_rect_of(header).unwrap().y, before.y);
    doc.set_attribute(header, "style", "position:static");
    doc.pump(&mut CrudeText);
    assert!(doc.viewport_rect_of(header).unwrap().y < before.y);
}

#[test]
fn focus_transfer_tolerates_a_target_removed_by_blur() {
    let mut doc = table("<input id=old><input id=next>");
    let old = doc.query("#old").unwrap();
    let next = doc.query("#next").unwrap();
    doc.on(old, EventKind::Blur, move |ctx, _| {
        ctx.post(move |doc| doc.remove(next))
    });
    doc.set_focus(Some(old), true);
    doc.set_focus(Some(next), true);
    assert_eq!(doc.focused(), None);
    assert!(doc.dom().get(next).is_none());
}

#[test]
fn table_resize_and_row_permutation_match_fresh_geometry() {
    let markup = "<style>table{width:80%}</style><table id=t><thead><th>Title</th></thead><tbody id=rows><tr id=a><td>First</td></tr><tr id=b><td>Second</td></tr></tbody></table>";
    let mut doc = table(markup);
    for width in [520.0, 540.0, 560.0] {
        doc.set_viewport(Size::new(width, 300.0));
        doc.pump(&mut CrudeText);
        let body = doc.query("#rows").unwrap();
        let first = doc.query("#a").unwrap();
        doc.inner.borrow_mut().el_append_child(body, first);
        doc.pump(&mut CrudeText);
        let a = doc.box_of(first).unwrap();
        let b = doc.box_of(doc.query("#b").unwrap()).unwrap();
        assert!(a.y > b.y);
        let mut fresh = table(&markup.replace(
            "<tr id=a><td>First</td></tr><tr id=b><td>Second</td></tr>",
            "<tr id=b><td>Second</td></tr><tr id=a><td>First</td></tr>",
        ));
        fresh.set_viewport(Size::new(width, 300.0));
        fresh.pump(&mut CrudeText);
        assert_eq!(a, fresh.box_of(fresh.query("#a").unwrap()).unwrap());
    }
}

mod source {
    use super::*;
    use crate::table::*;
    use rwg_value::Value;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct Feed {
        sink: Option<DataSink>,
        requests: Vec<RowsRequest>,
        finds: Vec<FindRequest>,
        locates: Vec<LocateRequest>,
        locatable: bool,
        edits: Vec<EditRequest>,
        snapshots: bool,
        tree: bool,
        detached: bool,
    }
    struct Source(Rc<RefCell<Feed>>, u64);
    impl DataSource for Source {
        fn schema(&self) -> Vec<SourceColumn> {
            vec![SourceColumn {
                id: "value".into(),
                label: "Value".into(),
                capabilities: ColumnCapabilities {
                    sortable: true,
                    searchable: true,
                    filterable: true,
                    editable: true,
                },
            }]
        }
        fn attach(&mut self, sink: DataSink) {
            sink.info(SourceInfo {
                view: 0,
                revision: 1,
                row_count: Some(self.1),
            })
            .unwrap();
            self.0.borrow_mut().sink = Some(sink);
        }
        fn request(&mut self, request: RowsRequest) {
            self.0.borrow_mut().requests.push(request);
        }
        fn is_tree(&self) -> bool {
            self.0.borrow().tree
        }
        fn supports_selection_snapshots(&self) -> bool {
            self.0.borrow().snapshots
        }
        fn supports_locate(&self) -> bool {
            self.0.borrow().locatable
        }
        fn locate(&mut self, request: LocateRequest) -> Result<(), String> {
            self.0.borrow_mut().locates.push(request);
            Ok(())
        }
        fn edit(&mut self, request: EditRequest) -> Result<(), String> {
            self.0.borrow_mut().edits.push(request);
            Ok(())
        }
        fn find(&mut self, request: FindRequest) -> Result<(), String> {
            self.0.borrow_mut().finds.push(request);
            Ok(())
        }
        fn detach(&mut self) {
            self.0.borrow_mut().detached = true;
        }
    }
    const HTML: &str = "<table id=t><template id=normal><td field=group header=Group></td><td field=value header=Value sortable searchable filterable></td></template><template id=merged><tr><td field=group rowspan=2></td><td field=value></td></tr><tr><td field=value></td></tr></template></table>";
    fn row(id: u64, group: &str, value: &str) -> RowData {
        RowData {
            id: RowId(id),
            tree: None,
            selected: None,
            selected_columns: Vec::new(),
            fields: Value::Map(vec![
                (Value::string("group"), Value::string(group)),
                (Value::string("value"), Value::string(value)),
            ]),
        }
    }
    fn setup(count: u64) -> (Document, TableHandle, Rc<RefCell<Feed>>) {
        let mut doc = table(HTML);
        let feed = Rc::new(RefCell::new(Feed::default()));
        let handle = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), count))
            .unwrap();
        doc.pump(&mut CrudeText);
        (doc, handle, feed)
    }

    #[test]
    fn editor_keeps_ime_origin_and_rejected_draft_then_accepts_a_versioned_commit() {
        let mut doc = table(&HTML.replace(
            "sortable searchable filterable",
            "sortable searchable filterable editable",
        ));
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1))
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![row(7, "A", "old")],
            }],
        );
        doc.pump(&mut CrudeText);
        let editor = h.begin_edit(&mut doc, RowId(7), "value".into()).unwrap();
        doc.pump(&mut CrudeText);
        doc.composition(Composition::Start);
        doc.composition(Composition::Update(CompositionData {
            text: "draft".into(),
            caret: 5,
            target: None,
        }));
        assert_eq!(h.edit_status(&doc, editor).unwrap(), EditStatus::Composing);
        assert!(h.commit_edit(&mut doc, editor).is_err());
        let other = {
            let mut d = doc.inner.borrow_mut();
            let other = d.dom.create_element("input");
            let body = d.body();
            d.el_append_child(body, other);
            other
        };
        doc.pump(&mut CrudeText);
        doc.set_focus(Some(other), true);
        doc.text_input("committed");
        doc.composition(Composition::End);
        assert!(
            doc.dom()
                .get_attribute(editor, "value")
                .unwrap()
                .contains("committed")
        );
        assert_eq!(doc.dom().get_attribute(other, "value").unwrap_or(""), "");
        let draft = Value::string(doc.dom().get_attribute(editor, "value").unwrap());
        h.commit_edit(&mut doc, editor).unwrap();
        let request = feed.borrow().edits.last().unwrap().clone();
        assert_eq!(request.original, Value::string("old"));
        assert_eq!(request.value, draft);
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .edited(EditReply {
                id: request.id,
                view: request.view,
                revision: request.revision,
                outcome: EditOutcome::Rejected("validation failed".into()),
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(h.edit_status(&doc, editor).unwrap(), EditStatus::Rejected);
        assert_eq!(
            Value::string(doc.dom().get_attribute(editor, "value").unwrap()),
            draft
        );
        assert_eq!(
            doc.dom().get_attribute(editor, "aria-invalid"),
            Some("true")
        );
        assert!(
            h.set_query(
                &mut doc,
                Query {
                    sort: vec![Sort {
                        column: "value".into(),
                        descending: true
                    }],
                    ..Default::default()
                }
            )
            .is_err()
        );
        h.commit_edit(&mut doc, editor).unwrap();
        let request = feed.borrow().edits.last().unwrap().clone();
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .edited(EditReply {
                id: request.id,
                view: request.view,
                revision: request.revision,
                outcome: EditOutcome::Accepted(Value::string("accepted")),
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        assert!(doc.dom().get(editor).is_none());
        assert!(
            doc.dom()
                .text_content(doc.query("tbody").unwrap())
                .contains("accepted")
        );
    }

    #[test]
    fn tree_projection_uses_stable_ids_and_native_expansion_semantics() {
        let mut doc = table(HTML);
        let feed = Rc::new(RefCell::new(Feed {
            tree: true,
            ..Default::default()
        }));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1))
            .unwrap();
        doc.pump(&mut CrudeText);
        let mut root = row(10, "A", "root");
        root.tree = Some(TreeRow {
            parent: None,
            level: 1,
            expandable: true,
            expanded: false,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![root.clone()],
            }],
        );
        doc.pump(&mut CrudeText);
        let parent = doc.query("tbody tr").unwrap();
        assert_eq!(
            doc.dom().get_attribute(parent, "aria-expanded"),
            Some("false")
        );
        h.set_expanded(&mut doc, RowId(10), true).unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(
            feed.borrow().requests.last().unwrap().query.expanded,
            vec![RowId(10)]
        );
        root.tree.as_mut().unwrap().expanded = true;
        let mut child = row(11, "A", "child");
        child.tree = Some(TreeRow {
            parent: Some(RowId(10)),
            level: 2,
            expandable: false,
            expanded: false,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        reply(
            &feed,
            vec![
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![root],
                },
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![child],
                },
            ],
        );
        doc.pump(&mut CrudeText);
        assert_eq!(doc.query_all("tbody tr").len(), 2);
        #[cfg(feature = "a11y")]
        {
            let tree = doc.accessibility_tree(1.0);
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.role() == accesskit::Role::TreeGrid)
            );
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.role() == accesskit::Role::Row
                        && n.is_expanded() == Some(true)
                        && n.supports_action(accesskit::Action::Collapse))
            );
        }
    }
    fn reply(feed: &Rc<RefCell<Feed>>, blocks: Vec<RowsBlock>) {
        let feed = feed.borrow();
        let r = feed.requests.last().unwrap();
        feed.sink
            .as_ref()
            .unwrap()
            .rows(RowsReply {
                id: r.id,
                view: r.view,
                revision: r.revision,
                start: r.range.start,
                blocks,
                reached_end: true,
            })
            .unwrap();
    }

    #[test]
    fn default_open_tree_collapses_and_keyboard_focus_stays_in_the_tree_column() {
        let mut doc = table(HTML);
        let feed = Rc::new(RefCell::new(Feed {
            tree: true,
            ..Default::default()
        }));
        doc.bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 2))
            .unwrap();
        doc.pump(&mut CrudeText);
        let mut root = row(10, "A", "root");
        root.tree = Some(TreeRow {
            parent: None,
            level: 1,
            expandable: true,
            expanded: true,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        let mut child = row(11, "B", "child");
        child.tree = Some(TreeRow {
            parent: Some(RowId(10)),
            level: 2,
            expandable: false,
            expanded: false,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        let block = |row| RowsBlock {
            template: "normal".into(),
            rows: vec![row],
        };
        reply(&feed, vec![block(root.clone()), block(child.clone())]);
        doc.pump(&mut CrudeText);
        click(&mut doc, "tbody tr[row-key='10'] td[field=group]");
        doc.key_down(
            NamedKey::ArrowLeft,
            Code::ArrowLeft,
            Default::default(),
            false,
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            feed.borrow().requests.last().unwrap().query.collapsed,
            vec![RowId(10)]
        );
        root.tree.as_mut().unwrap().expanded = false;
        reply(&feed, vec![block(root.clone())]);
        doc.pump(&mut CrudeText);
        doc.key_down(
            NamedKey::ArrowRight,
            Code::ArrowRight,
            Default::default(),
            false,
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            feed.borrow().requests.last().unwrap().query.expanded,
            vec![RowId(10)]
        );
        assert!(
            feed.borrow()
                .requests
                .last()
                .unwrap()
                .query
                .collapsed
                .is_empty()
        );
        root.tree.as_mut().unwrap().expanded = true;
        reply(&feed, vec![block(root), block(child)]);
        doc.pump(&mut CrudeText);
        let requests = feed.borrow().requests.len();
        doc.key_down(
            NamedKey::ArrowLeft,
            Code::ArrowLeft,
            Default::default(),
            false,
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            feed.borrow().requests.len(),
            requests + 1,
            "Left after expand must collapse immediately, even when schema order differs from cell order"
        );
        assert_eq!(
            feed.borrow().requests.last().unwrap().query.collapsed,
            vec![RowId(10)]
        );
    }

    #[test]
    fn tree_focus_lookup_supersedes_a_late_automatic_anchor_lookup() {
        let mut doc = table(&format!(
            "<style>thead{{position:sticky;top:0}}</style><div id=s style='height:40px;overflow:auto'>{}</div>",
            HTML.replace("</table>", "<tbody virtual></tbody></table>")
        ));
        let feed = Rc::new(RefCell::new(Feed {
            tree: true,
            locatable: true,
            ..Default::default()
        }));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 2))
            .unwrap();
        doc.pump(&mut CrudeText);
        let mut root = row(10, "A", "root");
        root.tree = Some(TreeRow {
            parent: None,
            level: 1,
            expandable: true,
            expanded: true,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        let mut child = row(11, "B", "child");
        child.tree = Some(TreeRow {
            parent: Some(RowId(10)),
            level: 2,
            expandable: false,
            expanded: false,
            position_in_set: Some(1),
            set_size: Some(1),
        });
        let block = |row| RowsBlock {
            template: "normal".into(),
            rows: vec![row],
        };
        reply(&feed, vec![block(root.clone()), block(child)]);
        doc.pump(&mut CrudeText);
        doc.scroll_to(doc.query("#s").unwrap(), 0.0, 5.0, false);
        doc.pump(&mut CrudeText);
        h.set_expanded(&mut doc, RowId(10), false).unwrap();
        doc.pump(&mut CrudeText);
        let locates = feed.borrow().locates.clone();
        assert_eq!(
            locates.len(),
            2,
            "query anchor and explicit parent focus are separate intents"
        );
        root.tree.as_mut().unwrap().expanded = false;
        reply(&feed, vec![block(root)]);
        let sink = feed.borrow().sink.as_ref().unwrap().clone();
        sink.found(FindReply {
            id: locates[1].id,
            view: locates[1].view,
            revision: locates[1].revision,
            found: Some(FoundRow {
                id: RowId(10),
                position: 0,
            }),
        })
        .unwrap();
        sink.found(FindReply {
            id: locates[0].id,
            view: locates[0].view,
            revision: locates[0].revision,
            found: Some(FoundRow {
                id: RowId(11),
                position: 1,
            }),
        })
        .unwrap();
        doc.pump(&mut CrudeText);
        doc.key_down(
            NamedKey::ArrowRight,
            Code::ArrowRight,
            Default::default(),
            false,
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            feed.borrow().requests.last().unwrap().query.expanded,
            vec![RowId(10)]
        );
    }

    #[test]
    fn source_selects_fixed_row_templates_and_generates_stylable_headers() {
        let (mut doc, handle, feed) = setup(3);
        reply(
            &feed,
            vec![
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(10, "A", "1")],
                },
                RowsBlock {
                    template: "merged".into(),
                    rows: vec![row(20, "B", "2"), row(21, "ignored", "3")],
                },
            ],
        );
        doc.pump(&mut CrudeText);
        assert_eq!(doc.query_all("thead > tr > th").len(), 2);
        assert_eq!(doc.query_all("tbody > tr").len(), 3);
        assert_eq!(doc.query_all("tbody > tr > td").len(), 5);
        let merged = doc.query("tbody td[rowspan='2']").unwrap();
        assert_eq!(doc.dom().text_content(merged), "B");
        assert_eq!(
            doc.dom()
                .text_content(doc.query("tr[row-key='21']").unwrap()),
            "3"
        );
        assert!(handle.columns(&doc).unwrap()[&ColumnId::from("value")].sortable);
        assert!(!doc.needs_pump());
    }

    #[test]
    fn wrong_record_count_rejects_the_whole_page() {
        let (mut doc, _, feed) = setup(2);
        reply(
            &feed,
            vec![
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(1, "A", "1")],
                },
                RowsBlock {
                    template: "merged".into(),
                    rows: vec![row(2, "B", "2")],
                },
            ],
        );
        doc.pump(&mut CrudeText);
        assert!(doc.query_all("tbody > tr").is_empty());
        assert_eq!(
            feed.borrow().requests.len(),
            1,
            "invalid source does not spin"
        );
    }

    #[test]
    fn rebind_and_page_replacement_close_sinks_and_reject_old_handles() {
        let (mut doc, old, feed) = setup(1);
        let old_sink = feed.borrow().sink.as_ref().unwrap().clone();
        let fresh = Rc::new(RefCell::new(Feed::default()));
        doc.bind_table(old.node(), Source(fresh.clone(), 0))
            .unwrap();
        assert!(!old_sink.is_alive());
        assert!(feed.borrow().detached);
        assert!(old.columns(&doc).is_err());
        let sink = fresh.borrow().sink.as_ref().unwrap().clone();
        doc.load_html("<table id=t></table>");
        assert!(!sink.is_alive());
        assert_eq!(sink.info(SourceInfo::default()), Err(SendError::Closed));
    }

    #[test]
    fn explicit_header_metadata_overrides_template_and_source_bounds_operations() {
        let mut doc = table(
            "<table id=t><thead><th field=value sortable=false searchable resizable>Custom</th><th field=group sortable>Group</th></thead><template id=normal><td field=value sortable fixed=false></td><td field=group></td></template></table>",
        );
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed, 0))
            .unwrap();
        let cols = h.columns(&doc).unwrap();
        let value = &cols[&ColumnId::from("value")];
        assert!(!value.sortable);
        assert!(value.searchable && value.resizable);
        assert!(!cols[&ColumnId::from("group")].sortable);
        assert_eq!(doc.query_all("thead").len(), 1);
    }

    #[test]
    fn new_query_discards_old_reply_and_capabilities_are_enforced() {
        let (mut doc, h, feed) = setup(1);
        let stale = feed.borrow().requests[0].clone();
        h.set_query(
            &mut doc,
            Query {
                sort: vec![Sort {
                    column: "value".into(),
                    descending: true,
                }],
                ..Query::default()
            },
        )
        .unwrap();
        doc.pump(&mut CrudeText);
        let sink = feed.borrow().sink.as_ref().unwrap().clone();
        std::thread::spawn(move || {
            sink.rows(RowsReply {
                id: stale.id,
                view: stale.view,
                revision: stale.revision,
                start: 0,
                blocks: vec![RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(1, "A", "stale")],
                }],
                reached_end: true,
            })
            .unwrap()
        })
        .join()
        .unwrap();
        doc.pump(&mut CrudeText);
        assert!(doc.query_all("tbody > tr").is_empty());
        assert_eq!(feed.borrow().requests.len(), 2);
        assert!(
            h.set_query(
                &mut doc,
                Query {
                    sort: vec![Sort {
                        column: "group".into(),
                        descending: false
                    }],
                    ..Query::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn compatible_keys_keep_rows_and_unchanged_descendants_across_async_views() {
        let (mut doc, handle, feed) = setup(2);
        let normal = |id, value: &str| RowsBlock {
            template: "normal".into(),
            rows: vec![row(id, "A", value)],
        };
        reply(&feed, vec![normal(10, "x"), normal(20, "y")]);
        doc.pump(&mut CrudeText);
        let rows = doc.query_all("tbody tr");
        let text = doc.dom().descendants(rows[0])[1];
        handle
            .set_query(
                &mut doc,
                Query {
                    sort: vec![Sort {
                        column: "value".into(),
                        descending: true,
                    }],
                    ..Query::default()
                },
            )
            .unwrap();
        doc.pump(&mut CrudeText);
        assert!(doc.query("tbody tr").is_none());
        reply(&feed, vec![normal(20, "y"), normal(10, "z")]);
        doc.pump(&mut CrudeText);
        assert_eq!(doc.query_all("tbody tr"), vec![rows[1], rows[0]]);
        assert_eq!(doc.dom().get_attribute(rows[0], "row-index"), Some("2"));
        assert!(doc.dom().has_state(rows[0], rwg_dom::StateKind::Even));
        assert!(!doc.dom().has_state(rows[0], rwg_dom::StateKind::Odd));
        assert_eq!(doc.dom().descendants(rows[0])[1], text);
        assert_eq!(doc.dom().text_content(rows[0]), "Az");
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .info(SourceInfo {
                view: 2,
                revision: 2,
                row_count: Some(2),
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(&feed, vec![normal(10, "a"), normal(20, "y")]);
        doc.pump(&mut CrudeText);
        assert_eq!(doc.query_all("tbody tr"), rows);
        assert_eq!(doc.dom().text_content(rows[0]), "Aa");
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .info(SourceInfo {
                view: 2,
                revision: 3,
                row_count: Some(2),
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![RowsBlock {
                template: "merged".into(),
                rows: vec![row(10, "A", "x"), row(20, "B", "y")],
            }],
        );
        doc.pump(&mut CrudeText);
        assert!(doc.query("tbody td[rowspan='2']").is_some());
        assert!(rows.iter().all(|&n| doc.dom().get(n).is_none()));
    }

    fn virtual_thumb(mode: &str) -> (Document, Rc<RefCell<Feed>>, crate::ScrollbarPart) {
        let doc = table(&format!(
            "<div id=s style='height:120px;overflow:auto;{mode}'>{}</div>",
            HTML.replace("</table>", "<tbody virtual></tbody></table>")
        ));
        let node = doc.query("#s").unwrap();
        bind_thumb(doc, node)
    }

    fn bind_thumb(
        mut doc: Document,
        node: NodeId,
    ) -> (Document, Rc<RefCell<Feed>>, crate::ScrollbarPart) {
        doc.set_animation_time(0.0);
        let feed = Rc::new(RefCell::new(Feed::default()));
        doc.bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1_000_000))
            .unwrap();
        doc.pump(&mut CrudeText);
        answer_requested_page(&feed, 1_000_000);
        doc.pump(&mut CrudeText);
        let y = doc.scrollbar_geom(node).unwrap().v_thumb.y;
        let part = crate::ScrollbarPart {
            node,
            axis: crate::SbAxis::Y,
            on_thumb: true,
            thumb_start: y,
        };
        (doc, feed, part)
    }

    #[test]
    fn page_thumb_accepts_deferred_on_html_or_body() {
        for selector in ["html", "body"] {
            let doc = table(&format!(
                "<style>{selector} {{ scrollbar-drag: deferred }}</style>{}",
                HTML.replace("</table>", "<tbody virtual></tbody></table>")
            ));
            let page = doc.document();
            let (mut doc, _, part) = bind_thumb(doc, page);
            doc.scrollbar_drag_to(part, part.thumb_start + 40.0);
            assert_eq!(doc.scroll_offset(page).y, 0.0, "{selector}");
            doc.scrollbar_drag_end();
            assert!(doc.scroll_offset(page).y > 0.0, "{selector}");
        }
    }

    #[test]
    fn virtual_thumb_requests_rows_during_drag_by_default() {
        let (mut doc, feed, part) = virtual_thumb("");
        doc.scrollbar_drag_to(part, part.thumb_start + 40.0);
        assert!(doc.scroll_offset(part.node).y > 0.0);
        doc.pump(&mut CrudeText);
        assert_eq!(feed.borrow().requests.len(), 2);
        answer_requested_page(&feed, 1_000_000);
        doc.pump(&mut CrudeText);
        let pos = doc.scroll_offset(part.node).y;
        doc.scrollbar_drag_to(part, part.thumb_start + 60.0);
        assert!(doc.scroll_offset(part.node).y > pos);
    }

    #[test]
    fn switching_to_live_cancels_the_old_thumb_preview() {
        let (mut doc, _, part) = virtual_thumb("scrollbar-drag: deferred");
        doc.scrollbar_drag_to(part, part.thumb_start + 40.0);
        assert_eq!(doc.scroll_offset(part.node).y, 0.0);
        doc.set_attribute(
            part.node,
            "style",
            "height:120px;overflow:auto;scrollbar-drag:live",
        );
        doc.pump(&mut CrudeText);
        doc.scrollbar_drag_to(part, part.thumb_start + 10.0);
        let live = doc.scroll_offset(part.node);
        assert!(live.y > 0.0);
        doc.scrollbar_drag_end();
        assert_eq!(doc.scroll_offset(part.node), live);
    }

    #[test]
    fn virtual_thumb_only_requests_rows_at_rest_or_on_release() {
        let (mut doc, feed, part) = virtual_thumb("scrollbar-drag: deferred");
        let node = part.node;
        let y = part.thumb_start;
        for i in 1..=4 {
            doc.set_animation_time(50.0 * i as f64);
            doc.scrollbar_drag_to(part, y + 10.0 * i as f32);
            doc.pump(&mut CrudeText);
            assert!(doc.scrollbar_geom(node).unwrap().v_thumb.y > y);
            assert_eq!(doc.scroll_offset(node).y, 0.0);
            assert_eq!(feed.borrow().requests.len(), 1);
        }
        assert!(doc.next_timer_in().unwrap() <= 120.0);
        doc.set_animation_time(321.0);
        doc.pump(&mut CrudeText);
        assert_eq!(feed.borrow().requests.len(), 2);
        let paused = doc.scroll_offset(node).y;
        assert!(paused > 0.0);
        doc.scrollbar_drag_to(part, y + 60.0);
        doc.scrollbar_drag_end();
        doc.pump(&mut CrudeText);
        assert_eq!(feed.borrow().requests.len(), 3);
        assert!(doc.scroll_offset(node).y > paused);
        doc.scrollbar_drag_to(part, y + 1000.0);
        doc.scrollbar_drag_end();
        doc.pump(&mut CrudeText);
        answer_requested_page(&feed, 1_000_000);
        doc.pump(&mut CrudeText);
        let last = doc
            .query("tr[row-key='1000000']")
            .expect("last record mounted");
        let port = doc.viewport_rect_of(node).unwrap();
        let bottom = doc.viewport_rect_of(last).unwrap().bottom();
        assert!((port.bottom() - bottom).abs() <= 1.0, "{bottom} {port:?}");
    }

    #[test]
    fn virtual_body_materializes_a_window_and_seeks_without_fake_dom_rows() {
        let mut doc = table(&format!(
            "<div id=s style='height:120px;overflow:auto'>{}</div>",
            HTML.replace("</table>", "<tbody virtual></tbody></table>")
        ));
        let feed = Rc::new(RefCell::new(Feed::default()));
        doc.bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 100_000))
            .unwrap();
        doc.pump(&mut CrudeText);
        let deliver = |feed: &Rc<RefCell<Feed>>| {
            let feed = feed.borrow();
            let r = feed.requests.last().unwrap();
            let blocks = r
                .range
                .clone()
                .map(|n| RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(n + 1, "A", &n.to_string())],
                })
                .collect();
            feed.sink
                .as_ref()
                .unwrap()
                .rows(RowsReply {
                    id: r.id,
                    view: r.view,
                    revision: r.revision,
                    start: r.range.start,
                    blocks,
                    reached_end: false,
                })
                .unwrap();
        };
        deliver(&feed);
        doc.pump(&mut CrudeText);
        assert_eq!(feed.borrow().requests[0].range, 0..256);
        assert!((5..=32).contains(&doc.query_all("tbody > tr").len()));
        let scroller = doc.query("#s").unwrap();
        let retained = doc.query("tr[row-key='11']").unwrap();
        let initial = doc.query_all("tbody > tr");
        doc.scroll_to(scroller, 0.0, 210.0, false);
        doc.pump(&mut CrudeText);
        assert_ne!(doc.query_all("tbody > tr"), initial);
        assert_eq!(doc.query("tr[row-key='11']"), Some(retained));
        assert_eq!(feed.borrow().requests.len(), 1);
        doc.scroll_to(scroller, 0.0, 500_000.0, false);
        doc.pump(&mut CrudeText);
        assert!(feed.borrow().requests.last().unwrap().range.start > 10_000);
        deliver(&feed);
        doc.pump(&mut CrudeText);
        assert!(doc.query_all("tbody > tr").len() <= 512);
        assert!(doc.query("tr[row-key='1']").is_none());
        assert!(doc.inner.borrow().dom.len() < 5000);
        assert!(
            doc.query_all("tbody > tr")
                .iter()
                .all(|&n| doc.dom().get_attribute(n, "row-key").is_some())
        );
    }

    fn answer_requested_page(feed: &Rc<RefCell<Feed>>, count: u64) {
        let feed = feed.borrow();
        let r = feed.requests.last().unwrap();
        let end = r.range.end.min(count);
        feed.sink
            .as_ref()
            .unwrap()
            .rows(RowsReply {
                id: r.id,
                view: r.view,
                revision: r.revision,
                start: r.range.start,
                blocks: (r.range.start..end)
                    .map(|p| RowsBlock {
                        template: "normal".into(),
                        rows: vec![row(p + 1, "A", &p.to_string())],
                    })
                    .collect(),
                reached_end: end == count,
            })
            .unwrap();
    }

    #[test]
    fn hundred_million_rows_keep_precise_physical_geometry_and_keyboard_end() {
        let mut doc = table(&format!(
            "<div id=s style='height:120px;overflow:auto'>{}</div>",
            HTML.replace("<table id=t>", "<table id=t selection=multiple>")
                .replace("</table>", "<tbody virtual></tbody></table>")
        ));
        let feed = Rc::new(RefCell::new(Feed {
            snapshots: true,
            ..Default::default()
        }));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 100_000_000))
            .unwrap();
        doc.pump(&mut CrudeText);
        answer_requested_page(&feed, 100_000_000);
        doc.pump(&mut CrudeText);
        click(&mut doc, "tbody tr[row-key='1'] td[field=value]");
        doc.key_down(
            NamedKey::End,
            Code::End,
            Modifiers {
                shift: true,
                ..Default::default()
            },
            false,
        );
        doc.pump(&mut CrudeText);
        assert!(feed.borrow().requests.last().unwrap().range.start > 99_999_000);
        answer_requested_page(&feed, 100_000_000);
        for _ in 0..4 {
            doc.pump(&mut CrudeText);
        }
        let row = doc.query("tbody tr[row-key='100000000']").unwrap();
        assert_eq!(doc.dom().get_attribute(row, "aria-selected"), Some("true"));
        let selected = h.selection(&doc).unwrap();
        assert!(selected.rows.is_empty());
        assert_eq!(selected.ranges.len(), 1);
        assert_eq!(selected.ranges[0].rows, 0..100_000_000);
        let b = doc.viewport_rect_of(row).unwrap();
        let port = doc.viewport_rect_of(doc.query("#s").unwrap()).unwrap();
        assert!(
            b.y >= port.y - 1.0 && b.bottom() <= port.bottom() + 1.0,
            "{b:?}, {port:?}"
        );
        assert!(doc.box_of(h.node()).unwrap().h < 4_100_000.0);
        assert!(doc.query_all("tbody > tr").len() <= 512);
    }

    #[cfg(feature = "a11y")]
    #[test]
    fn offscreen_accessibility_realizes_without_focus_and_rejects_an_old_view() {
        let mut doc = table(&format!(
            "<div style='height:120px;overflow:auto'>{}</div>",
            HTML.replace("</table>", "<tbody virtual></tbody></table>")
        ));
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 100_000))
            .unwrap();
        doc.pump(&mut CrudeText);
        answer_requested_page(&feed, 100_000);
        doc.pump(&mut CrudeText);
        let tree = doc.accessibility_tree(1.0);
        let generation = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == accesskit::Role::Table)
            .unwrap()
            .1
            .class_name()
            .unwrap()
            .to_string();
        assert!(doc.accessibility_table_request(
            h.node(),
            &generation,
            90_001,
            1,
            AccessibilityTableAction::Realize
        ));
        doc.pump(&mut CrudeText);
        answer_requested_page(&feed, 100_000);
        doc.pump(&mut CrudeText);
        assert!(doc.query("tbody tr[row-key='90001']").is_some());
        assert_eq!(doc.focused(), None);
        h.set_query(
            &mut doc,
            Query {
                sort: vec![Sort {
                    column: "value".into(),
                    descending: true,
                }],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!doc.accessibility_table_request(
            h.node(),
            &generation,
            90_001,
            1,
            AccessibilityTableAction::Realize
        ));
    }

    #[test]
    fn checkbox_editors_keep_typed_values_and_lock_pending_commits() {
        let mut doc = table(
            "<table id=t><template id=normal><td field=value editable><input type=checkbox field=value></td></template></table>",
        );
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1))
            .unwrap();
        doc.pump(&mut CrudeText);
        let record = RowData::new(
            RowId(7),
            Value::Map(vec![(Value::string("value"), Value::Bool(true))]),
        );
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![record],
            }],
        );
        doc.pump(&mut CrudeText);
        let editor = doc.query("tbody input").unwrap();
        assert!(doc.dom().has_state(editor, rwg_dom::StateKind::Checked));
        assert_eq!(doc.dom().get_attribute(editor, "value"), None);
        h.begin_edit(&mut doc, RowId(7), "value".into()).unwrap();
        doc.set_state(editor, rwg_dom::StateKind::Checked, false);
        h.commit_edit(&mut doc, editor).unwrap();
        assert_eq!(
            feed.borrow().edits.last().unwrap().value,
            Value::Bool(false)
        );
        assert!(doc.dom().get_attribute(editor, "disabled").is_some());
        let request = feed.borrow().edits.last().unwrap().id;
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .error(request, "validation failed")
            .unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(doc.dom().get_attribute(editor, "disabled"), None);
        h.cancel_edit(&mut doc, editor).unwrap();
        assert!(doc.dom().has_state(editor, rwg_dom::StateKind::Checked));
    }

    #[cfg(feature = "textarea")]
    #[test]
    fn authored_textarea_restores_its_native_value_on_cancel() {
        let mut doc = table(
            "<table id=t><template id=normal><td field=value editable><textarea field=value></textarea></td></template></table>",
        );
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1))
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![row(7, "A", "original")],
            }],
        );
        doc.pump(&mut CrudeText);
        let editor = h.begin_edit(&mut doc, RowId(7), "value".into()).unwrap();
        doc.set_property(editor, "value", &Value::string("draft"))
            .unwrap()
            .unwrap();
        assert_eq!(
            doc.get_property(editor, "value"),
            Some(Value::string("draft"))
        );
        h.cancel_edit(&mut doc, editor).unwrap();
        assert_eq!(
            doc.get_property(editor, "value"),
            Some(Value::string("original"))
        );
    }

    #[test]
    fn template_local_ids_and_editor_contents_survive_edit_lifetimes() {
        let mut doc = table(
            "<table id=t><template id=normal><td field=value editable><label id=label for=entry>Value</label><b id=entry field=value></b></td></template></table>",
        );
        let feed = Rc::new(RefCell::new(Feed::default()));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 2))
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(7, "A", "old")],
                },
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(8, "B", "other")],
                },
            ],
        );
        doc.pump(&mut CrudeText);
        let labels = doc.query_all("tbody label");
        let ids: Vec<_> = labels
            .iter()
            .map(|&n| doc.dom().get_attribute(n, "for").unwrap().to_string())
            .collect();
        assert_ne!(ids[0], ids[1]);
        let content = doc.dom().element_by_id(&ids[0]).unwrap();
        let editor = h.begin_edit(&mut doc, RowId(7), "value".into()).unwrap();
        assert_eq!(doc.dom().get_attribute(editor, "aria-label"), Some("Value"));
        h.cancel_edit(&mut doc, editor).unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(doc.dom().element_by_id(&ids[0]), Some(content));
        assert_eq!(doc.dom().text_content(content), "old");
        let editor = h.begin_edit(&mut doc, RowId(7), "value".into()).unwrap();
        h.commit_edit(&mut doc, editor).unwrap();
        let r = feed.borrow().edits.last().unwrap().clone();
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .edited(EditReply {
                id: r.id,
                view: r.view,
                revision: r.revision + 1,
                outcome: EditOutcome::Accepted(Value::string("wrong")),
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(h.edit_status(&doc, editor).unwrap(), EditStatus::Rejected);
        assert_eq!(doc.dom().get_attribute(editor, "readonly"), None);
        h.cancel_edit(&mut doc, editor).unwrap();
        assert_eq!(doc.dom().element_by_id(&ids[0]), Some(content));
    }

    #[test]
    fn restored_ranges_with_the_same_view_number_but_another_sort_need_source_membership() {
        for cells in [false, true] {
            let unit = if cells { "selection-unit=cell" } else { "" };
            let mut doc = table(&HTML.replace("id=t", &format!("id=t {unit}")));
            let feed = Rc::new(RefCell::new(Feed {
                snapshots: true,
                ..Default::default()
            }));
            let h = doc
                .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 2))
                .unwrap();
            doc.pump(&mut CrudeText);
            let sorted = |descending| Query {
                sort: vec![Sort {
                    column: "value".into(),
                    descending,
                }],
                ..Default::default()
            };
            h.set_query(&mut doc, sorted(false)).unwrap();
            doc.pump(&mut CrudeText);
            let page = |selected| {
                let mut last = row(9, "A", "z");
                if selected {
                    if cells {
                        last.selected_columns.push("value".into());
                    } else {
                        last.selected = Some(true);
                    }
                }
                vec![row(7, "A", "a"), last]
                    .into_iter()
                    .map(|r| RowsBlock {
                        template: "normal".into(),
                        rows: vec![r],
                    })
                    .collect()
            };
            reply(&feed, page(false));
            doc.pump(&mut CrudeText);
            // A second binding's first sort also has view 2, but its first
            // record is the last one here.
            let request = feed.borrow().requests.last().unwrap().clone();
            let range = SelectionRange {
                view: request.view,
                revision: request.revision,
                query: sorted(true),
                rows: 0..1,
                columns: if cells { vec!["value".into()] } else { vec![] },
            };
            h.set_selection(
                &mut doc,
                SelectionSnapshot {
                    ranges: vec![range.clone()],
                    ..Default::default()
                },
            )
            .unwrap();
            doc.pump(&mut CrudeText);
            assert!(doc.query("tbody [aria-selected='true']").is_none());
            assert_eq!(
                feed.borrow().requests.last().unwrap().selection.ranges,
                [range]
            );
            reply(&feed, page(true));
            doc.pump(&mut CrudeText);
            let selected = if cells {
                "tbody tr[row-key='9'] td[field=value]"
            } else {
                "tbody tr[row-key='9']"
            };
            assert_eq!(
                doc.query_all("tbody [aria-selected='true']"),
                [doc.query(selected).unwrap()]
            );
        }
    }

    #[test]
    fn foreign_selection_snapshot_refreshes_a_complete_nonvirtual_cache() {
        let (mut doc, h, feed) = setup(1);
        // This capability is captured at bind, so create a capable binding.
        feed.borrow_mut().snapshots = true;
        let h = doc.bind_table(h.node(), Source(feed.clone(), 1)).unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![row(7, "A", "value")],
            }],
        );
        doc.pump(&mut CrudeText);
        h.set_selection(
            &mut doc,
            SelectionSnapshot {
                ranges: vec![SelectionRange {
                    view: 99,
                    revision: 1,
                    query: Query::default(),
                    rows: 10..20,
                    columns: vec![],
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let before = feed.borrow().requests.len();
        doc.pump(&mut CrudeText);
        assert_eq!(feed.borrow().requests.len(), before + 1);
        let mut selected = row(7, "A", "value");
        selected.selected = Some(true);
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![selected],
            }],
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            doc.dom()
                .get_attribute(doc.query("tbody tr").unwrap(), "aria-selected"),
            Some("true")
        );
    }

    #[test]
    fn source_mailbox_rejects_unbounded_pages_and_work() {
        let (_doc, _h, feed) = setup(1);
        let sink = feed.borrow().sink.as_ref().unwrap().clone();
        assert_eq!(
            sink.rows(RowsReply {
                id: 1,
                view: 1,
                revision: 1,
                start: 0,
                blocks: vec![RowsBlock {
                    template: "normal".into(),
                    rows: (0..4097)
                        .map(|id| RowData::new(RowId(id), Value::Null))
                        .collect()
                }],
                reached_end: false
            }),
            Err(SendError::TooLarge)
        );
        for _ in 0..64 {
            sink.info(SourceInfo {
                view: 1,
                revision: 1,
                row_count: Some(1),
            })
            .unwrap();
        }
        assert_eq!(sink.info(SourceInfo::default()), Err(SendError::Full));
    }

    #[test]
    fn errors_use_the_shared_diagnostics_router() {
        use rwg_diagnostics::{Diagnostic, DiagnosticSink};
        use std::sync::{Arc, Mutex};
        #[derive(Default)]
        struct Capture(Mutex<Vec<Diagnostic>>);
        impl DiagnosticSink for Capture {
            fn emit(&self, diagnostic: &Diagnostic) {
                self.0.lock().unwrap().push(diagnostic.clone());
            }
        }
        let (mut doc, h, feed) = setup(1);
        let capture = Arc::new(Capture::default());
        doc.diagnostics().set_sink(capture.clone());
        assert!(
            h.set_query(
                &mut doc,
                Query {
                    sort: vec![Sort {
                        column: "missing".into(),
                        descending: false
                    }],
                    ..Query::default()
                }
            )
            .is_err()
        );
        reply(
            &feed,
            vec![RowsBlock {
                template: "missing".into(),
                rows: vec![row(1, "A", "1")],
            }],
        );
        doc.pump(&mut CrudeText);
        assert!(
            capture
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|d| d.target == "engine.table")
        );
        assert!(
            capture
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|d| d.target == "engine.table.source")
        );
    }

    #[test]
    fn revealing_cached_rows_cancels_the_previous_request_and_preserves_selection() {
        let (mut doc, h, feed) = setup(2);
        reply(
            &feed,
            [7, 9]
                .into_iter()
                .map(|id| RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(id, "A", "value")],
                })
                .collect(),
        );
        doc.pump(&mut CrudeText);
        h.set_selection(
            &mut doc,
            SelectionSnapshot {
                rows: vec![RowId(7)],
                ..Default::default()
            },
        )
        .unwrap();
        let first = h.reveal(&mut doc, RowId(7), "value".into()).unwrap();
        let second = h.reveal(&mut doc, RowId(9), "value".into()).unwrap();
        let target = FoundRow {
            id: RowId(9),
            position: 1,
        };
        assert_eq!(first.status(), FindStatus::Canceled);
        assert_eq!(second.status(), FindStatus::Revealing(target));
        doc.pump(&mut CrudeText);
        assert_eq!(second.status(), FindStatus::Found(Some(target)));
        assert_eq!(doc.focused(), Some(h.node()));
        // Moving focus within the same table does not fire another focus event.
        h.reveal(&mut doc, RowId(7), "value".into()).unwrap();
        doc.pump(&mut CrudeText);
        let row = doc.query("tbody tr[row-key='7']").unwrap();
        assert_eq!(
            doc.dom().get_attribute(h.node(), "aria-activedescendant"),
            doc.dom().get_attribute(row, "id")
        );
        assert_eq!(h.selection(&doc).unwrap().rows, [RowId(7)]);
        assert!(h.reveal(&mut doc, RowId(11), "value".into()).is_err());
        assert!(feed.borrow().locates.is_empty());
    }

    #[cfg(feature = "a11y")]
    #[test]
    fn accessibility_can_exclude_and_restore_a_cell_in_a_source_range() {
        use AccessibilityTableAction as Action;
        let mut doc = table(&HTML.replace("id=t", "id=t selection=multiple selection-unit=cell"));
        let feed = Rc::new(RefCell::new(Feed {
            snapshots: true,
            ..Default::default()
        }));
        let h = doc
            .bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 1))
            .unwrap();
        doc.pump(&mut CrudeText);
        reply(
            &feed,
            vec![RowsBlock {
                template: "normal".into(),
                rows: vec![row(7, "A", "value")],
            }],
        );
        doc.pump(&mut CrudeText);
        let request = feed.borrow().requests[0].clone();
        let range = SelectionRange {
            view: request.view,
            revision: request.revision,
            query: request.query,
            rows: 0..1,
            columns: vec!["group".into(), "value".into()],
        };
        h.set_selection(
            &mut doc,
            SelectionSnapshot {
                ranges: vec![range.clone()],
                ..Default::default()
            },
        )
        .unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(doc.query_all("tbody td[aria-selected='true']").len(), 2);
        let tree = doc.accessibility_tree(1.0);
        let generation = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == accesskit::Role::Table)
            .unwrap()
            .1
            .class_name()
            .unwrap();
        let cell = SelectedCell {
            row: RowId(7),
            column: "value".into(),
        };
        // The generated header precedes the source row.
        assert!(doc.accessibility_table_request(h.node(), generation, 1, 1, Action::Remove));
        doc.pump(&mut CrudeText);
        let removed = h.selection(&doc).unwrap();
        assert_eq!(removed.excluded_cells, std::slice::from_ref(&cell));
        assert_eq!(
            doc.query_all("tbody td[aria-selected='true']"),
            [doc.query("tbody td[field=group]").unwrap()]
        );
        assert!(doc.accessibility_table_request(h.node(), generation, 1, 1, Action::Add));
        doc.pump(&mut CrudeText);
        let restored = h.selection(&doc).unwrap();
        assert!(restored.excluded_cells.is_empty());
        assert_eq!(restored.cells, [cell]);
        assert_eq!(restored.ranges, [range]);
        assert_eq!(doc.query_all("tbody td[aria-selected='true']").len(), 2);
        assert!(doc.focused().is_none());
        assert_eq!(feed.borrow().requests.len(), 1);
    }

    #[test]
    fn source_search_uses_view_ids_and_activates_the_matching_record() {
        let (mut doc, h, feed) = setup(2);
        reply(
            &feed,
            vec![
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(10, "A", "one")],
                },
                RowsBlock {
                    template: "normal".into(),
                    rows: vec![row(11, "B", "two")],
                },
            ],
        );
        doc.pump(&mut CrudeText);
        let operation = h
            .find(
                &mut doc,
                FindSpec {
                    column: "value".into(),
                    text: "two".into(),
                    from: None,
                    backwards: false,
                },
            )
            .unwrap();
        let first = feed.borrow().finds[0].clone();
        let newer = h
            .find(
                &mut doc,
                FindSpec {
                    column: "value".into(),
                    text: "one".into(),
                    from: None,
                    backwards: false,
                },
            )
            .unwrap();
        assert_eq!(operation.status(), FindStatus::Canceled);
        let request = feed.borrow().finds[1].clone();
        let sink = feed.borrow().sink.as_ref().unwrap().clone();
        sink.found(FindReply {
            id: first.id,
            view: first.view,
            revision: first.revision,
            found: Some(FoundRow {
                id: RowId(11),
                position: 1,
            }),
        })
        .unwrap();
        sink.found(FindReply {
            id: request.id,
            view: request.view,
            revision: request.revision,
            found: Some(FoundRow {
                id: RowId(10),
                position: 0,
            }),
        })
        .unwrap();
        doc.pump(&mut CrudeText);
        assert_eq!(
            newer.status(),
            FindStatus::Found(Some(FoundRow {
                id: RowId(10),
                position: 0
            }))
        );
        assert_eq!(
            doc.dom()
                .get_attribute(doc.query("tr[row-key='10']").unwrap(), "aria-selected"),
            Some("true")
        );
    }

    #[cfg(feature = "a11y")]
    #[test]
    fn source_accessibility_counts_records_and_reports_logical_row_indices() {
        let mut doc = table(&HTML.replace("</table>", "<tbody virtual></tbody></table>"));
        let feed = Rc::new(RefCell::new(Feed::default()));
        doc.bind_table(doc.query("#t").unwrap(), Source(feed.clone(), 100_000))
            .unwrap();
        doc.pump(&mut CrudeText);
        let request = feed.borrow().requests[0].clone();
        feed.borrow()
            .sink
            .as_ref()
            .unwrap()
            .rows(RowsReply {
                id: request.id,
                view: request.view,
                revision: request.revision,
                start: 0,
                blocks: vec![RowsBlock {
                    template: "merged".into(),
                    rows: vec![row(1, "A", "1"), row(2, "A", "2")],
                }],
                reached_end: false,
            })
            .unwrap();
        doc.pump(&mut CrudeText);
        let tree = doc.accessibility_tree(1.0);
        let table = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == accesskit::Role::Table)
            .unwrap();
        assert_eq!(table.1.row_count(), Some(100_001));
        assert_eq!(table.1.column_count(), Some(2));
        let spanning = tree
            .nodes
            .iter()
            .find(|(_, n)| n.row_span() == Some(2))
            .unwrap();
        assert_eq!(spanning.1.row_index(), Some(1));
        assert_eq!(spanning.1.column_index(), Some(0));
    }
}

#[test]
fn ordinary_sort_moves_merged_blocks_and_preserves_dom_selection() {
    let mut doc = table(
        "<table selection=multiple><thead><th field=value sortable>Value</th><th>Detail</th></thead><tbody><tr id=b><td id=bc rowspan=2>B</td><td>one</td></tr><tr id=b2><td>two</td></tr><tr id=a><td id=ac>A</td><td>three</td></tr></tbody></table>",
    );
    click(&mut doc, "#bc");
    doc.pump(&mut CrudeText);
    let b = doc.query("#b").unwrap();
    assert_eq!(doc.dom().get_attribute(b, "aria-selected"), Some("true"));
    click(&mut doc, "th[sortable]");
    doc.pump(&mut CrudeText);
    let ids: Vec<_> = doc
        .query_all("tbody > tr")
        .iter()
        .map(|&n| doc.dom().get_attribute(n, "id").unwrap().to_string())
        .collect();
    assert_eq!(ids, ["a", "b", "b2"]);
    assert_eq!(doc.query("#b"), Some(b));
    assert_eq!(doc.dom().get_attribute(b, "aria-selected"), Some("true"));
}

#[test]
fn ordinary_sort_default_action_can_be_canceled() {
    let mut doc = table(
        "<table><thead><th field=value sortable>Value</th></thead><tbody><tr id=b><td>B</td></tr><tr id=a><td>A</td></tr></tbody></table>",
    );
    let header = doc.query("th").unwrap();
    doc.on(header, EventKind::Click, |_, e| e.prevent_default());
    click(&mut doc, "th");
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query("tbody > tr:first-child"), doc.query("#b"));
}

#[test]
fn ordinary_keyboard_and_shift_range_share_selected_states() {
    let mut doc = table(
        "<table selection=multiple><tbody><tr id=a><td id=ac>A</td></tr><tr id=b><td>B</td></tr><tr id=c><td>C</td></tr></tbody></table>",
    );
    click(&mut doc, "#ac");
    doc.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
        false,
    );
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query_all("tbody tr[aria-selected='true']").len(), 2);
    assert_eq!(
        doc.dom()
            .get_attribute(doc.query("#c").unwrap(), "aria-selected"),
        Some("false")
    );
}

#[test]
fn cell_selection_uses_a_rectangle_and_one_owner_for_merged_cells() {
    let mut doc = table(
        "<table selection=multiple selection-unit=cell><tbody><tr><td id=a rowspan=2 field=a>A</td><td id=b field=b>B</td></tr><tr><td id=c field=b>C</td></tr></tbody></table>",
    );
    click(&mut doc, "#a");
    doc.key_down(
        NamedKey::ArrowRight,
        Code::ArrowRight,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        false,
    );
    doc.key_down(
        NamedKey::ArrowDown,
        Code::ArrowDown,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        false,
    );
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query_all("td[aria-selected='true']").len(), 3);
    let active = doc
        .dom()
        .get_attribute(doc.query("table").unwrap(), "aria-activedescendant")
        .unwrap()
        .to_string();
    assert_eq!(doc.dom().element_by_id(&active), doc.query("#c"));
}

#[test]
fn ordinary_filter_keeps_merged_blocks_and_restores_the_original_nodes() {
    let mut doc = table(
        "<table id=t><thead><th field=value filterable searchable>Value</th><th>Detail</th></thead><tbody><tr id=a><td rowspan=2>Alpha</td><td>one</td></tr><tr id=b><td>two</td></tr><tr id=c><td>Beta</td><td>three</td></tr></tbody></table>",
    );
    let t = doc.query("#t").unwrap();
    let a = doc.query("#a").unwrap();
    doc.filter_table(
        t,
        &[crate::table::Filter {
            column: "value".into(),
            text: "Alpha".into(),
        }],
    )
    .unwrap();
    doc.pump(&mut CrudeText);
    assert!(doc.box_of(a).is_some());
    assert!(doc.box_of(doc.query("#b").unwrap()).is_some());
    assert!(doc.box_of(doc.query("#c").unwrap()).is_none());
    assert!(
        doc.find_in_table(t, "value".into(), "Beta", None, false)
            .unwrap()
            .is_none()
    );
    doc.filter_table(t, &[]).unwrap();
    doc.pump(&mut CrudeText);
    assert_eq!(doc.query("#a"), Some(a));
    assert!(
        doc.find_in_table(t, "value".into(), "Beta", None, false)
            .unwrap()
            .is_some()
    );
}

#[test]
fn native_resize_obeys_css_limits_and_updates_the_shared_column() {
    let mut doc = table(
        "<style>th:first-child{width:80px;min-width:60px;max-width:120px}</style><table><thead><th id=h field=a resizable>A</th><th field=b fixed>B</th></thead><tbody><tr><td id=a>one</td><td>two</td></tr></tbody></table>",
    );
    let header = doc.query("#h").unwrap();
    let rect = doc.box_of(header).unwrap();
    assert_eq!(rect.w, doc.box_of(doc.query("#a").unwrap()).unwrap().w);
    let start = Point::new(rect.right() - 1.0, rect.y + rect.h / 2.0);
    doc.pointer_moved(start, Modifiers::default(), 0);
    doc.pointer_down(start, MouseButton::Left, Modifiers::default());
    let to = Point::new(start.x + 100.0, start.y);
    doc.pointer_moved(to, Modifiers::default(), crate::events::buttons::LEFT);
    doc.pointer_up(to, MouseButton::Left, Modifiers::default());
    doc.pump(&mut CrudeText);
    assert_eq!(doc.box_of(header).unwrap().w, 120.0);
    assert_eq!(doc.box_of(doc.query("#a").unwrap()).unwrap().w, 120.0);
}

#[test]
fn ordinary_page_navigation_uses_the_scrollport_height() {
    let rows: String = (0..12)
        .map(|i| format!("<tr id=r{i}><td id=c{i}>Row {i}</td></tr>"))
        .collect();
    let mut doc = table(&format!(
        "<div style='height:60px;overflow:auto'><table selection=multiple><tbody>{rows}</tbody></table></div>"
    ));
    click(&mut doc, "#c0");
    doc.key_down(
        NamedKey::PageDown,
        Code::PageDown,
        Default::default(),
        false,
    );
    doc.pump(&mut CrudeText);
    assert_eq!(
        doc.dom()
            .get_attribute(doc.query("#r3").unwrap(), "aria-selected"),
        Some("true")
    );
}

#[test]
fn inline_table_rowspan_keeps_row_clipping_and_retained_effects() {
    let markup = "<table style='display:inline-table'><tbody><tr id=r style='overflow:hidden;opacity:0.5;transform:translateX(5px)'><td id=span rowspan=2 style='background:red'>Merged</td><td>First</td></tr><tr style='background:blue'><td>Second</td></tr></tbody></table>";
    let mut doc = table(markup);
    let row = doc.query("#r").unwrap();
    let cell = doc.query("#span").unwrap();
    let list = doc.display_list();
    let span = list
        .spans()
        .iter()
        .find(|s| s.owner == rwg_dom::node_key(cell))
        .unwrap();
    let mut clips = Vec::new();
    for cmd in &list.cmds()[..span.start as usize] {
        match cmd {
            rwg_gfx::DrawCmd::PushClip { rect, .. } => clips.push(*rect),
            rwg_gfx::DrawCmd::PopClip => {
                clips.pop();
            }
            _ => {}
        }
    }
    assert!(
        clips.contains(&doc.box_of(row).unwrap()),
        "postponed cell lost its row clip"
    );
    doc.set_attribute(
        row,
        "style",
        "overflow:hidden;opacity:0.4;transform:translateX(15px)",
    );
    doc.pump(&mut CrudeText);
    let fresh = table(&markup.replace(
        "opacity:0.5;transform:translateX(5px)",
        "opacity:0.4;transform:translateX(15px)",
    ));
    assert_eq!(doc.display_list().cmds(), fresh.display_list().cmds());
}
