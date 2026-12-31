use super::*;
use rwg_geom::{Point, Size};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Default)]
struct Model {
    sink: Option<DataSink>,
    requests: Vec<ChildrenRequest>,
    name: String,
    automatic: bool,
    roots: u64,
    canceled: Vec<u64>,
    edits: Vec<EditRequest>,
    reject: bool,
    snapshots: bool,
    accepted: Option<Value>,
    defer_edits: bool,
}
struct Source(Rc<RefCell<Model>>);
fn reply(model: &Model, request: ChildrenRequest) -> ChildrenReply {
    let count = if request.parent == Parent::Root {
        model.roots
    } else {
        3
    };
    let end = request.range.end.min(count);
    let items = (request.range.start..end)
        .map(|p| {
            let id = match request.parent {
                Parent::Root => p + 1,
                Parent::Item(id) => id.0 * 1_000_000 + p + 1,
            };
            let mut item = Item::new(
                ItemId(id),
                "normal",
                Value::string(format!("{} {id}", model.name)),
            );
            if request.parent == Parent::Root && p == 0 {
                item.children = ChildHint::Present;
            }
            item
        })
        .collect();
    ChildrenReply {
        request,
        items,
        total: Some(count),
        reached_end: end == count,
    }
}
impl DataSource for Source {
    fn supports_selection_snapshots(&self) -> bool {
        self.0.borrow().snapshots
    }
    fn attach(&mut self, sink: DataSink) {
        self.0.borrow_mut().sink = Some(sink);
    }
    fn request_children(&mut self, request: ChildrenRequest) {
        let mut model = self.0.borrow_mut();
        model.requests.push(request.clone());
        if model.automatic {
            model
                .sink
                .as_ref()
                .unwrap()
                .children(reply(&model, request))
                .unwrap();
        }
    }
    fn cancel(&mut self, id: u64) {
        self.0.borrow_mut().canceled.push(id);
    }
    fn locate(&mut self, request: LocateRequest) -> Result<(), String> {
        let model = self.0.borrow();
        let path = if request.item.0 <= model.roots {
            Some(vec![Location {
                id: request.item,
                index: request.item.0 - 1,
            }])
        } else {
            None
        };
        model
            .sink
            .as_ref()
            .unwrap()
            .located(LocatedReply {
                id: request.id,
                path,
            })
            .unwrap();
        Ok(())
    }
    fn find(&mut self, request: SearchRequest) -> Result<(), String> {
        let model = self.0.borrow();
        let path = request
            .text
            .parse::<u64>()
            .ok()
            .filter(|&id| id > 0 && id <= model.roots)
            .map(|id| {
                vec![Location {
                    id: ItemId(id),
                    index: id - 1,
                }]
            });
        model
            .sink
            .as_ref()
            .unwrap()
            .located(LocatedReply {
                id: request.id,
                path,
            })
            .unwrap();
        Ok(())
    }
    fn editable(&self, field: &str) -> bool {
        field == "."
    }
    fn edit(&mut self, request: EditRequest) -> Result<(), String> {
        let mut model = self.0.borrow_mut();
        if model.defer_edits {
            model.edits.push(request);
            return Ok(());
        }
        let reply = EditReply {
            id: request.id,
            item: request.item,
            generation: request.generation,
            outcome: if model.reject {
                EditOutcome::Rejected("name rejected".into())
            } else {
                EditOutcome::Accepted(
                    model
                        .accepted
                        .clone()
                        .unwrap_or_else(|| request.value.clone()),
                )
            },
        };
        model.edits.push(request);
        model.sink.as_ref().unwrap().edited(reply).unwrap();
        Ok(())
    }
}
fn setup(count: u64, automatic: bool) -> (Document, TreeHandle, Rc<RefCell<Model>>) {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 300.0));
    doc.load_html("<style>body{margin:0}ul[type=tree]{width:300px;height:180px;overflow:auto}li{line-height:24px}</style><ul type=tree id=t selection=multiple><template id=normal><li><span field=. editable></span></li></template></ul>");
    let model = Rc::new(RefCell::new(Model {
        roots: count,
        automatic,
        name: "Item".into(),
        ..Default::default()
    }));
    let root = doc.query("#t").unwrap();
    let h = doc.bind_tree(root, Source(model.clone())).unwrap();
    (doc, h, model)
}
fn pump(doc: &mut Document) {
    for _ in 0..4 {
        doc.pump(&mut crate::CrudeText);
    }
}

#[test]
fn stable_window_repairs_external_row_attributes() {
    let (mut doc, h, _) = setup(30, true);
    pump(&mut doc);
    let row = h.item_node(&doc, ItemId(1)).unwrap();
    let attr = |doc: &Document, name| doc.dom().get_attribute(row, name).unwrap().to_owned();
    let position = attr(&doc, ident::TREE_POSITION);
    let depth = attr(&doc, ident::TREE_DEPTH);
    let style = attr(&doc, ident::STYLE);
    doc.set_attribute(row, ident::TREE_POSITION, &format!("0{position}"));
    doc.set_attribute(row, ident::TREE_DEPTH, &format!("+{depth}"));
    doc.set_attribute(row, ident::STYLE, "color:red;--tree-depth:123");
    pump(&mut doc);
    assert_eq!(h.item_node(&doc, ItemId(1)), Some(row));
    assert_eq!(attr(&doc, ident::TREE_POSITION), position);
    assert_eq!(attr(&doc, ident::TREE_DEPTH), depth);
    assert_eq!(attr(&doc, ident::STYLE), format!("color:red{style}"));
}

#[test]
fn consecutive_keys_wait_for_children_and_f2_edits_the_final_item() {
    let (mut doc, h, model) = setup(100, false);
    let sink = model.borrow().sink.clone().unwrap();
    let request = model.borrow().requests[0].clone();
    sink.children(reply(&model.borrow(), request)).unwrap();
    pump(&mut doc);
    doc.set_focus(Some(h.node), true);
    for key in [
        NamedKey::ArrowRight,
        NamedKey::ArrowDown,
        NamedKey::ArrowDown,
        NamedKey::F2,
    ] {
        doc.key_down(key, crate::Code::Unidentified, Default::default(), false);
    }
    let request = model
        .borrow()
        .requests
        .iter()
        .rev()
        .find(|r| r.parent == Parent::Item(ItemId(1)))
        .unwrap()
        .clone();
    sink.children(reply(&model.borrow(), request)).unwrap();
    pump(&mut doc);
    assert_eq!(h.active_id(&doc).unwrap(), Some(ItemId(1_000_002)));
    let editor = {
        let d = doc.inner.borrow();
        d.trees[&h.node].source.as_ref().unwrap().edits[&ItemId(1_000_002)].editor
    };
    assert_eq!(doc.focused(), Some(editor));
}

#[test]
fn item_text_write_uses_source_without_creating_an_editor_or_changing_focus() {
    let (mut doc, h, model) = setup(3, true);
    pump(&mut doc);
    let node = h.item_node(&doc, ItemId(1)).unwrap();
    let label = doc
        .dom()
        .children(node)
        .find(|n| doc.dom().get_attribute(*n, "field") == Some("."))
        .unwrap();
    doc.set_attribute(label, "role", "label");
    pump(&mut doc);
    h.set_item_text(&mut doc, node, "Renamed").unwrap();
    pump(&mut doc);
    assert_eq!(h.item_text(&doc, node).unwrap(), "Renamed");
    assert_eq!(model.borrow().edits.len(), 1);
    assert!(doc.query("input").is_none());
    assert_eq!(doc.focused(), None);
    model.borrow_mut().reject = true;
    h.set_item_text(&mut doc, node, "Rejected").unwrap();
    pump(&mut doc);
    assert_eq!(h.item_text(&doc, node).unwrap(), "Renamed");
}

#[test]
fn async_text_writes_ignore_mismatched_replies_and_retire_on_invalidation() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    model.borrow_mut().defer_edits = true;
    let node = h.item_node(&doc, ItemId(1)).unwrap();
    let label = doc.query("#t li span").unwrap();
    doc.set_attribute(label, "role", "label");
    pump(&mut doc);
    h.set_item_text(&mut doc, node, "New").unwrap();
    let request = model.borrow().edits.last().unwrap().clone();
    let sink = model.borrow().sink.clone().unwrap();
    sink.edited(EditReply {
        id: request.id,
        item: ItemId(2),
        generation: request.generation,
        outcome: EditOutcome::Accepted(Value::string("Wrong")),
    })
    .unwrap();
    pump(&mut doc);
    assert!(h.item_text(&doc, node).unwrap().starts_with("Item"));
    sink.edited(EditReply {
        id: request.id,
        item: request.item,
        generation: request.generation,
        outcome: EditOutcome::Accepted(Value::string("New")),
    })
    .unwrap();
    pump(&mut doc);
    assert_eq!(h.item_text(&doc, node).unwrap(), "New");
    h.set_item_text(&mut doc, node, "Stale").unwrap();
    let request = model.borrow().edits.last().unwrap().clone();
    model.borrow_mut().automatic = false;
    h.invalidate_children(&mut doc, Parent::Root).unwrap();
    pump(&mut doc);
    assert!(model.borrow().canceled.contains(&request.id));
    sink.edited(EditReply {
        id: request.id,
        item: request.item,
        generation: request.generation,
        outcome: EditOutcome::Accepted(Value::string("Stale")),
    })
    .unwrap();
    pump(&mut doc);
    assert!(!h.item_text(&doc, node).unwrap().contains("Stale"));
}

#[test]
fn line_styles_do_not_request_children_and_stale_counts_are_not_terminal() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    let requests = model.borrow().requests.len();
    doc.set_attribute(h.node, "style", "tree-lines:branches");
    pump(&mut doc);
    assert_eq!(model.borrow().requests.len(), requests);
    assert_eq!(
        doc.inner.borrow().trees[&h.node]
            .source
            .as_ref()
            .unwrap()
            .last_sibling(ItemId(1)),
        Some(false)
    );
    model.borrow_mut().automatic = false;
    h.invalidate_children(&mut doc, Parent::Root).unwrap();
    pump(&mut doc);
    assert_eq!(
        doc.inner.borrow().trees[&h.node]
            .source
            .as_ref()
            .unwrap()
            .last_sibling(ItemId(1)),
        None
    );
}

#[test]
fn enter_and_f2_after_payload_eviction_use_the_logical_item() {
    let (mut doc, h, _) = setup(100_000, true);
    pump(&mut doc);
    doc.set_focus(Some(h.node), true);
    let item = h.item_node(&doc, ItemId(1)).unwrap();
    h.select(&mut doc, item, Default::default()).unwrap();
    doc.inner
        .borrow_mut()
        .trees
        .get_mut(&h.node)
        .unwrap()
        .source
        .as_mut()
        .unwrap()
        .options
        .cache_pages = 1;
    doc.scroll_by(h.node, 0.0, 1_000_000.0);
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(1)).is_none());
    assert_eq!(h.active_id(&doc).unwrap(), Some(ItemId(1)));
    let activated = Rc::new(RefCell::new(Vec::new()));
    let observed = activated.clone();
    doc.on(h.node, EventKind::Activate, move |ctx, event| {
        observed.borrow_mut().push(
            ctx.dom()
                .get_attribute(event.target, "tree-source-id")
                .unwrap()
                .to_string(),
        )
    });
    doc.key_down(
        NamedKey::Enter,
        crate::Code::Unidentified,
        Default::default(),
        false,
    );
    pump(&mut doc);
    assert_eq!(&*activated.borrow(), &["1"]);
    doc.scroll_by(h.node, 0.0, 1_000_000.0);
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(1)).is_none());
    doc.key_down(
        NamedKey::F2,
        crate::Code::Unidentified,
        Default::default(),
        false,
    );
    pump(&mut doc);
    let d = doc.inner.borrow();
    let editor = d.trees[&h.node].source.as_ref().unwrap().edits[&ItemId(1)].editor;
    assert_eq!(d.focused, Some(editor));
}

#[test]
fn pending_keyboard_navigation_does_not_take_focus_back_from_another_control() {
    let (mut doc, h, _) = setup(1000, true);
    pump(&mut doc);
    let other = {
        let mut d = doc.inner.borrow_mut();
        let node = d.dom.create_element("input");
        let body = d.body();
        d.el_append_child(body, node);
        node
    };
    pump(&mut doc);
    doc.set_focus(Some(h.node), true);
    doc.key_down(
        NamedKey::End,
        crate::Code::Unidentified,
        Default::default(),
        false,
    );
    doc.set_focus(Some(other), true);
    pump(&mut doc);
    assert_eq!(doc.focused(), Some(other));
    assert_eq!(h.active_id(&doc).unwrap(), Some(ItemId(1)));
}

#[test]
fn refresh_removing_a_focused_caption_control_does_not_pin_a_phantom_row() {
    let (mut doc, h, model) = setup(2, true);
    pump(&mut doc);
    let row = h.item_node(&doc, ItemId(1)).unwrap();
    let input = {
        let mut d = doc.inner.borrow_mut();
        let input = d.dom.create_element("input");
        d.el_append_child(row, input);
        input
    };
    pump(&mut doc);
    doc.set_focus(Some(input), true);
    model
        .borrow()
        .sink
        .as_ref()
        .unwrap()
        .replace_children(
            Parent::Root,
            vec![Item::new(ItemId(2), "normal", Value::string("Remaining"))],
        )
        .unwrap();
    pump(&mut doc);
    assert_eq!(doc.focused(), Some(h.node));
    assert!(doc.dom().get(row).is_none());
    assert!(doc.dom().get(input).is_none());
}

#[test]
fn accepted_edit_retires_reads_captured_before_the_commit() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    model.borrow_mut().automatic = false;
    h.invalidate_children(&mut doc, Parent::Root).unwrap();
    pump(&mut doc);
    let request = model.borrow().requests.last().unwrap().clone();
    let response = reply(&model.borrow(), request.clone());
    let editor = h.begin_edit(&mut doc, ItemId(1), ".").unwrap();
    model
        .borrow()
        .sink
        .as_ref()
        .unwrap()
        .children(response)
        .unwrap();
    pump(&mut doc);
    doc.set_attribute(editor, "value", "Renamed");
    h.commit_edit(&mut doc, ItemId(1)).unwrap();
    pump(&mut doc);
    assert!(model.borrow().canceled.contains(&request.id));
    let node = h.item_node(&doc, ItemId(1)).unwrap();
    assert_eq!(caption(&doc.inner.borrow(), node), "Renamed");
}

#[test]
fn accepted_edit_payload_is_included_in_cache_eviction() {
    let (mut doc, h, model) = setup(1000, true);
    pump(&mut doc);
    doc.inner
        .borrow_mut()
        .trees
        .get_mut(&h.node)
        .unwrap()
        .source
        .as_mut()
        .unwrap()
        .options
        .cache_bytes = 64_000;
    model.borrow_mut().accepted = Some(Value::string("x".repeat(100_000)));
    h.begin_edit(&mut doc, ItemId(1), ".").unwrap();
    h.commit_edit(&mut doc, ItemId(1)).unwrap();
    pump(&mut doc);
    let op = h.reveal(&mut doc, ItemId(900)).unwrap();
    pump(&mut doc);
    assert_eq!(op.status(), NavigationStatus::Found(ItemId(900)));
    let d = doc.inner.borrow();
    let source = d.trees[&h.node].source.as_ref().unwrap();
    assert!(
        source.find_item(ItemId(1)).is_none(),
        "accepted payload was invisible to the cache byte budget"
    );
}

#[test]
fn deferred_refresh_wakes_again_after_the_last_editor_finishes() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    let editor = h.begin_edit(&mut doc, ItemId(1), ".").unwrap();
    model
        .borrow()
        .sink
        .as_ref()
        .unwrap()
        .invalidate_children(Parent::Root)
        .unwrap();
    doc.pump(&mut crate::CrudeText);
    let old_count = model.borrow().requests.len();
    doc.set_attribute(editor, "value", "Renamed");
    h.commit_edit(&mut doc, ItemId(1)).unwrap();
    doc.pump(&mut crate::CrudeText);
    assert!(
        doc.needs_pump(),
        "retained topology had no wake after edit acceptance"
    );
    for _ in 0..12 {
        if !doc.needs_pump() {
            break;
        }
        doc.pump(&mut crate::CrudeText);
    }
    assert!(!doc.needs_pump());
    assert!(model.borrow().requests.len() > old_count);
}

#[test]
fn height_change_above_the_viewport_preserves_the_visible_anchor() {
    let (mut doc, h, _) = setup(1000, true);
    pump(&mut doc);
    doc.scroll_by(h.node, 0.0, 500.0);
    pump(&mut doc);
    let (id, relative, above) = {
        let d = doc.inner.borrow();
        let port = window::viewport(&d, h.node).1;
        let source = d.trees[&h.node].source.as_ref().unwrap();
        let (&id, m) = source
            .mounted
            .iter()
            .find(|(_, m)| {
                d.viewport_rect_of(m.node)
                    .is_some_and(|r| r.y <= port.y && r.bottom() > port.y)
            })
            .unwrap();
        let above = source
            .mounted
            .values()
            .find(|m| {
                d.viewport_rect_of(m.node)
                    .is_some_and(|r| r.bottom() < port.y - 20.0)
            })
            .unwrap()
            .node;
        (id, d.viewport_rect_of(m.node).unwrap().y - port.y, above)
    };
    doc.set_attribute(above, "style", "min-height:100px");
    pump(&mut doc);
    let d = doc.inner.borrow();
    let port = window::viewport(&d, h.node).1;
    let node = d.trees[&h.node].source.as_ref().unwrap().mounted[&id].node;
    assert!((d.viewport_rect_of(node).unwrap().y - port.y - relative).abs() < 1.0);
}

fn tree_thumb(doc: &Document, node: NodeId) -> crate::ScrollbarPart {
    crate::ScrollbarPart {
        node,
        axis: crate::SbAxis::Y,
        on_thumb: true,
        thumb_start: doc.scrollbar_geom(node).unwrap().v_thumb.y,
    }
}

#[test]
fn thumb_capture_suppresses_row_hover_across_virtual_layouts() {
    for mode in ["live", "deferred"] {
        let (mut doc, h, _) = setup(100_000, true);
        doc.set_attribute(h.node, "style", &format!("scrollbar-drag:{mode}"));
        doc.set_animation_time(0.0);
        pump(&mut doc);
        let over_row = Point::new(90.0, 12.0);
        let hovered = |doc: &Document| doc.inner.borrow().trees[&h.node].hovered.is_some();
        doc.pointer_moved(over_row, Default::default(), 0);
        pump(&mut doc);
        assert!(hovered(&doc));
        let part = tree_thumb(&doc, h.node);
        let p = doc.scrollbar_geom(h.node).unwrap().v_thumb.center();
        doc.scrollbar_drag_start(part, p);
        assert!(!hovered(&doc));
        doc.pointer_moved(over_row, Default::default(), crate::events::buttons::LEFT);
        doc.scrollbar_drag_to(part, part.thumb_start + 75.0);
        pump(&mut doc);
        assert!(!hovered(&doc));
        doc.set_animation_time(150.0);
        pump(&mut doc);
        assert!(doc.scroll_offset(h.node).y > 0.0);
        assert!(!hovered(&doc));
        doc.scrollbar_drag_end();
        pump(&mut doc);
        assert!(hovered(&doc), "{mode}");
    }
}

#[test]
fn large_tree_thumb_loads_during_drag_by_default() {
    let (mut doc, h, model) = setup(100_000, true);
    doc.set_animation_time(0.0);
    pump(&mut doc);
    let initial = model.borrow().requests.len();
    let part = tree_thumb(&doc, h.node);
    doc.scrollbar_drag_to(part, part.thumb_start + 75.0);
    pump(&mut doc);
    assert!(doc.scroll_offset(h.node).y > 0.0);
    assert!(model.borrow().requests.len() > initial);
}

#[test]
fn single_page_tree_thumb_stays_live_even_with_deferred_style() {
    let (mut doc, h, _) = setup(256, true);
    doc.set_attribute(h.node, "style", "scrollbar-drag: deferred");
    pump(&mut doc);
    let part = tree_thumb(&doc, h.node);
    doc.scrollbar_drag_to(part, part.thumb_start + 75.0);
    assert!(doc.scroll_offset(h.node).y > 0.0);
}

#[test]
fn large_tree_thumb_defers_loading_until_release() {
    let (mut doc, h, model) = setup(100_000, true);
    doc.set_attribute(h.node, "style", "scrollbar-drag: deferred");
    doc.set_animation_time(0.0);
    pump(&mut doc);
    let initial = model.borrow().requests.len();
    let node = h.node;
    let part = tree_thumb(&doc, node);
    doc.scrollbar_drag_to(part, part.thumb_start + 75.0);
    pump(&mut doc);
    assert_eq!(doc.scroll_offset(node).y, 0.0);
    assert!(doc.scrollbar_geom(node).unwrap().v_thumb.y > part.thumb_start);
    assert_eq!(model.borrow().requests.len(), initial);
    doc.scrollbar_drag_end();
    pump(&mut doc);
    assert!(doc.scroll_offset(node).y > 0.0);
    assert!(model.borrow().requests.len() > initial);
}

#[test]
fn wheel_animation_is_not_rolled_back_by_the_virtual_scroll_anchor() {
    let (mut doc, h, _) = setup(1000, true);
    pump(&mut doc);
    doc.set_animation_time(0.0);
    pump(&mut doc);
    let p = rwg_geom::Point::new(100.0, 50.0);
    doc.wheel_notched(p, 0.0, 48.0, Default::default());
    for time in [0.0, 75.0, 150.0] {
        doc.set_animation_time(time);
        pump(&mut doc);
    }
    assert!((doc.scroll_offset(h.node).y - 48.0).abs() < 0.1);
    assert!(doc.query_all("#t li").len() < 128);
}

#[test]
fn a_small_mouse_scroll_reuses_the_materialized_rows_and_layout() {
    let (mut doc, h, _) = setup(1000, true);
    pump(&mut doc);
    let rows = doc.query_all("#t li");
    doc.wheel(
        rwg_geom::Point::new(100.0, 50.0),
        0.0,
        1.0,
        Default::default(),
    );
    let stats = doc.pump_timed(&mut crate::CrudeText);
    assert_eq!(doc.query_all("#t li"), rows);
    assert_eq!(stats.layout, std::time::Duration::ZERO);
    assert!((doc.scroll_offset(h.node).y - 1.0).abs() < 0.1);
}

#[test]
fn layout_correction_during_a_wheel_keeps_the_animation_and_target() {
    let (mut doc, h, _) = setup(1000, true);
    pump(&mut doc);
    doc.scroll_by(h.node, 0.0, 500.0);
    pump(&mut doc);
    doc.set_animation_time(0.0);
    pump(&mut doc);
    doc.wheel_notched(
        rwg_geom::Point::new(100.0, 50.0),
        0.0,
        48.0,
        Default::default(),
    );
    doc.set_animation_time(75.0);
    pump(&mut doc);
    let above = {
        let d = doc.inner.borrow();
        let port = window::viewport(&d, h.node).1;
        d.trees[&h.node]
            .source
            .as_ref()
            .unwrap()
            .mounted
            .values()
            .find(|m| {
                d.viewport_rect_of(m.node)
                    .is_some_and(|r| r.bottom() < port.y - 20.0)
            })
            .unwrap()
            .node
    };
    let old_height = doc.box_of(above).unwrap().h;
    doc.set_attribute(above, "style", "min-height:100px");
    doc.set_animation_time(100.0);
    pump(&mut doc);
    assert!(doc.inner.borrow().animations.scrolls.contains_key(&h.node));
    doc.set_animation_time(150.0);
    pump(&mut doc);
    assert!((doc.scroll_offset(h.node).y - (548.0 + 100.0 - old_height)).abs() < 1.0);
}

#[test]
fn reparented_snapshot_keeps_identity_when_new_parent_reply_arrives_first() {
    let (mut doc, h, model) = setup(2, false);
    let sink = model.borrow().sink.clone().unwrap();
    let request = model.borrow().requests[0].clone();
    let mut roots = reply(&model.borrow(), request);
    for item in &mut roots.items {
        item.children = ChildHint::Present;
    }
    sink.children(roots).unwrap();
    pump(&mut doc);
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    h.set_item_expanded(&mut doc, ItemId(2), true).unwrap();
    pump(&mut doc);
    let requests = model.borrow().requests.clone();
    for parent in [1, 2] {
        let r = requests
            .iter()
            .rev()
            .find(|r| r.parent == Parent::Item(ItemId(parent)))
            .unwrap()
            .clone();
        let items = if parent == 1 {
            vec![Item::new(ItemId(42), "normal", Value::string("Moved"))]
        } else {
            Vec::new()
        };
        let count = items.len() as u64;
        sink.children(ChildrenReply {
            request: r,
            items,
            total: Some(count),
            reached_end: true,
        })
        .unwrap();
    }
    pump(&mut doc);
    let original = h.item_node(&doc, ItemId(42)).unwrap();
    h.select(&mut doc, original, Default::default()).unwrap();
    sink.invalidate_children(Parent::Item(ItemId(1))).unwrap();
    sink.invalidate_children(Parent::Item(ItemId(2))).unwrap();
    pump(&mut doc);
    let requests = model.borrow().requests.clone();
    for parent in [2, 1] {
        let r = requests
            .iter()
            .rev()
            .find(|r| r.parent == Parent::Item(ItemId(parent)))
            .unwrap()
            .clone();
        let items = if parent == 2 {
            vec![Item::new(ItemId(42), "normal", Value::string("Moved"))]
        } else {
            Vec::new()
        };
        let count = items.len() as u64;
        sink.children(ChildrenReply {
            request: r,
            items,
            total: Some(count),
            reached_end: true,
        })
        .unwrap();
    }
    pump(&mut doc);

    assert_eq!(h.item_node(&doc, ItemId(42)), Some(original));
    assert_eq!(h.selection(&doc).unwrap().ids, vec![ItemId(42)]);
}

#[test]
fn unloaded_range_is_never_silently_truncated() {
    let (mut doc, h, _) = setup(100_000, true);
    pump(&mut doc);
    let first = h.item_node(&doc, ItemId(1)).unwrap();
    h.select(&mut doc, first, Modifiers::default()).unwrap();
    let op = h.reveal(&mut doc, ItemId(99_999)).unwrap();
    pump(&mut doc);
    assert_eq!(op.status(), NavigationStatus::Found(ItemId(99_999)));
    let last = h.item_node(&doc, ItemId(99_999)).unwrap();
    assert!(
        h.select(
            &mut doc,
            last,
            Modifiers {
                shift: true,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(h.selection(&doc).unwrap().ids, vec![ItemId(1)]);
    doc.inner
        .borrow_mut()
        .trees
        .get_mut(&h.node)
        .unwrap()
        .source
        .as_mut()
        .unwrap()
        .selection_snapshots = true;
    h.select(
        &mut doc,
        last,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    )
    .unwrap();
    let snapshot = h.selection(&doc).unwrap();
    assert_eq!(snapshot.ranges.len(), 1);
    assert_eq!(snapshot.ranges[0].children, 0..99_999);
    assert!(doc.query_all("#t li").len() < 100);
    let op = h.reveal(&mut doc, ItemId(50_000)).unwrap();
    pump(&mut doc);
    assert_eq!(op.status(), NavigationStatus::Found(ItemId(50_000)));
    let middle = h.item_node(&doc, ItemId(50_000)).unwrap();
    assert_eq!(
        doc.dom().get_attribute(middle, "aria-selected"),
        Some("true")
    );
    h.select(
        &mut doc,
        middle,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    )
    .unwrap();
    pump(&mut doc);
    assert_eq!(
        doc.dom().get_attribute(middle, "aria-selected"),
        Some("false")
    );
    assert!(
        h.selection(&doc)
            .unwrap()
            .excluded
            .contains(&ItemId(50_000))
    );
}

#[cfg(feature = "a11y")]
#[test]
fn virtual_accessibility_discovery_publishes_offscreen_items_without_dom() {
    let (mut doc, h, _) = setup(100_000_000, true);
    pump(&mut doc);
    let generation = doc.inner.borrow().trees[&h.node]
        .source
        .as_ref()
        .unwrap()
        .generation(Parent::Root);
    assert!(doc.accessibility_tree_request(
        h.node,
        h.binding,
        Parent::Root,
        generation,
        99_999_999,
        None,
        AccessibilityTreeAction::Publish
    ));
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(100_000_000)).is_none());
    let tree = doc.accessibility_tree(1.0);
    let (semantic, item) = tree
        .nodes
        .iter()
        .find(|(_, n)| {
            n.class_name()
                .is_some_and(|s| s.starts_with(&format!("rwg.tree-item:{}:100000000:", h.binding)))
        })
        .unwrap();
    assert_eq!(item.label(), Some("Item 100000000"));
    assert_eq!(item.position_in_set(), Some(99_999_999));
    assert!(doc.accessibility_action(&accesskit::ActionRequest {
        action: accesskit::Action::ScrollIntoView,
        target_node: *semantic,
        target_tree: accesskit::TreeId::ROOT,
        data: None
    }));
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(100_000_000)).is_some());
    let realized = doc.accessibility_tree(1.0);
    assert!(realized.nodes.iter().any(|(id, _)| id == semantic));
}

#[cfg(feature = "a11y")]
#[test]
fn virtual_accessibility_keeps_logical_parentage_and_versioned_actions() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    pump(&mut doc);
    let tree = doc.accessibility_tree(1.0);
    let (parent, p) = tree
        .nodes
        .iter()
        .find(|(_, n)| {
            n.class_name()
                .is_some_and(|s| s.starts_with(&format!("rwg.tree-item:{}:1:", h.binding)))
        })
        .unwrap();
    let (child, c) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Item 1000001"))
        .unwrap();
    assert!(p.children().contains(child));
    assert_eq!(c.level(), Some(1));
    assert_ne!(parent, child);
    model
        .borrow()
        .sink
        .as_ref()
        .unwrap()
        .invalidate_children(Parent::Root)
        .unwrap();
    pump(&mut doc);
    assert!(!doc.accessibility_tree_request(
        h.node,
        h.binding,
        Parent::Root,
        0,
        0,
        Some(ItemId(1)),
        AccessibilityTreeAction::Select
    ));
}

#[test]
fn evicted_parent_payload_preserves_expanded_topology_and_fresh_generations() {
    let (mut doc, h, model) = setup(1000, true);
    pump(&mut doc);
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    pump(&mut doc);
    let mut d = doc.inner.borrow_mut();
    let source = d.trees.get_mut(&h.node).unwrap().source.as_mut().unwrap();
    source.options.cache_pages = 1;
    source.request(Parent::Root, 900);
    drop(d);
    pump(&mut doc);
    {
        let mut d = doc.inner.borrow_mut();
        let source = d.trees.get_mut(&h.node).unwrap().source.as_mut().unwrap();
        source.evict(&HashSet::new());
        assert!(
            source
                .branches
                .values()
                .map(|b| b.pages.len())
                .sum::<usize>()
                <= 1
        );
        assert!(source.metadata(ItemId(1)).is_some());
        source.project();
        assert!(
            source
                .projection
                .iter()
                .any(|s| matches!(s.kind, window::Kind::Item { id: ItemId(1), .. }))
        );
        source.branch(Parent::Item(ItemId(999))).count = Some(0);
        let old = source.generation(Parent::Item(ItemId(999)));
        source.evict(&HashSet::new());
        assert!(source.generation(Parent::Item(ItemId(999))) > old);
    }
    assert!(model.borrow().requests.len() > 1);
}

#[test]
fn source_loads_roots_then_children_on_expansion_without_script_or_grid() {
    let (mut doc, h, model) = setup(100, true);
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(1)).is_some());
    assert!(
        model
            .borrow()
            .requests
            .iter()
            .all(|r| r.parent == Parent::Root)
    );
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    pump(&mut doc);
    assert!(
        model
            .borrow()
            .requests
            .iter()
            .any(|r| r.parent == Parent::Item(ItemId(1)))
    );
    assert!(h.item_node(&doc, ItemId(1_000_001)).is_some());
    assert!(doc.query_all("li[tree-source-id]").len() < 40);
}

#[test]
fn refresh_preserves_existing_dom_and_updates_fields() {
    let (mut doc, h, model) = setup(20, true);
    pump(&mut doc);
    let first = h.item_node(&doc, ItemId(1)).unwrap();
    h.select(&mut doc, first, Default::default()).unwrap();
    model.borrow_mut().name = "Changed".into();
    h.invalidate_children(&mut doc, Parent::Root).unwrap();
    doc.pump(&mut crate::CrudeText);
    assert_eq!(h.item_node(&doc, ItemId(1)), Some(first));
    pump(&mut doc);
    assert_eq!(h.item_node(&doc, ItemId(1)), Some(first));
    assert!(doc.dom().text_content(first).contains("Changed 1"));
    assert_eq!(h.selection(&doc).unwrap().ids, vec![ItemId(1)]);
}

#[test]
fn invalidated_request_reply_cannot_overwrite_the_new_generation() {
    let (mut doc, h, model) = setup(10, false);
    let old = model.borrow().requests[0].clone();
    let sink = model.borrow().sink.as_ref().unwrap().clone();
    sink.invalidate_children(Parent::Root).unwrap();
    doc.pump(&mut crate::CrudeText);
    assert!(model.borrow().canceled.contains(&old.id));
    sink.children(reply(&model.borrow(), old)).unwrap();
    doc.pump(&mut crate::CrudeText);
    assert!(h.item_node(&doc, ItemId(1)).is_none());
    let current = model.borrow().requests.last().unwrap().clone();
    sink.children(reply(&model.borrow(), current)).unwrap();
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(1)).is_some());
}

#[test]
fn child_invalidation_is_lazy_while_collapsed() {
    let (mut doc, h, model) = setup(5, true);
    pump(&mut doc);
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    pump(&mut doc);
    h.set_item_expanded(&mut doc, ItemId(1), false).unwrap();
    pump(&mut doc);
    let before = model.borrow().requests.len();
    h.invalidate_children(&mut doc, Parent::Item(ItemId(1)))
        .unwrap();
    pump(&mut doc);
    assert_eq!(model.borrow().requests.len(), before);
    h.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    pump(&mut doc);
    assert!(model.borrow().requests.len() > before);
}

#[test]
fn huge_declared_count_keeps_dom_and_cache_bounded() {
    let (mut doc, h, _) = setup(100_000_000, true);
    pump(&mut doc);
    assert!(doc.query_all("li[tree-source-id]").len() < 50);
    doc.scroll_to(h.node(), 0.0, 4_000_000.0, false);
    pump(&mut doc);
    assert!(doc.query_all("li[tree-source-id]").len() < 50);
    let d = doc.inner.borrow();
    let s = d.trees[&h.node()].source.as_ref().unwrap();
    assert!(
        s.branches
            .values()
            .map(|b| b.pages.values().map(|p| p.items.len()).sum::<usize>())
            .sum::<usize>()
            < 2000
    );
    assert!(s.mounted.keys().any(|id| id.0 > 90_000_000));
}

#[test]
fn worker_sink_is_send_and_old_binding_replies_are_closed() {
    let (mut doc, h, model) = setup(4, false);
    let sink = model.borrow().sink.as_ref().unwrap().clone();
    let request = model.borrow().requests[0].clone();
    let response = reply(&model.borrow(), request);
    let worker_sink = sink.clone();
    std::thread::spawn(move || worker_sink.children(response).unwrap())
        .join()
        .unwrap();
    pump(&mut doc);
    assert!(h.item_node(&doc, ItemId(1)).is_some());
    doc.detach_tree_source(h.node()).unwrap();
    assert!(!sink.is_alive());
    assert_eq!(
        sink.invalidate_children(Parent::Root),
        Err(SendError::Closed)
    );
}

#[test]
fn mailbox_and_payload_are_bounded() {
    let (_doc, _h, model) = setup(1, false);
    let sink = model.borrow().sink.as_ref().unwrap().clone();
    for i in 0..MAX_MESSAGES {
        sink.invalidate_children(Parent::Item(ItemId(i as u64)))
            .unwrap();
    }
    assert_eq!(sink.invalidate_children(Parent::Root), Err(SendError::Full));
    // Completing an editor cannot be starved by deferred topology messages.
    sink.edited(EditReply {
        id: 1,
        item: ItemId(1),
        generation: 0,
        outcome: EditOutcome::Accepted(Value::string("Renamed")),
    })
    .unwrap();
    for i in 1..16 {
        sink.error(i, "failed").unwrap();
    }
    assert_eq!(sink.error(17, "failed"), Err(SendError::Full));
    assert_eq!(
        sink.replace_children(
            Parent::Root,
            vec![Item::new(ItemId(1), "normal", Value::Null); MAX_ITEMS + 1]
        ),
        Err(SendError::TooLarge)
    );
}

#[test]
fn end_key_loads_the_last_page_and_selects_its_stable_id() {
    let (mut doc, h, _) = setup(100_000_000, true);
    pump(&mut doc);
    doc.set_focus(Some(h.node()), true);
    doc.key_down(
        NamedKey::End,
        crate::Code::Unidentified,
        Default::default(),
        false,
    );
    pump(&mut doc);
    assert_eq!(h.selection(&doc).unwrap().ids, vec![ItemId(100_000_000)]);
    assert!(h.item_node(&doc, ItemId(100_000_000)).is_some());
}

#[test]
fn stable_lookup_and_search_reveal_uncached_items() {
    let (mut doc, h, _) = setup(100_000, true);
    pump(&mut doc);
    let operation = h.reveal(&mut doc, ItemId(90_001)).unwrap();
    pump(&mut doc);
    assert_eq!(operation.status(), NavigationStatus::Found(ItemId(90_001)));
    assert!(h.item_node(&doc, ItemId(90_001)).is_some());
    let operation = h.find(&mut doc, "17", false).unwrap();
    pump(&mut doc);
    assert_eq!(operation.status(), NavigationStatus::Found(ItemId(17)));
    let absent = h.reveal(&mut doc, ItemId(200_000)).unwrap();
    pump(&mut doc);
    assert_eq!(absent.status(), NavigationStatus::NotFound);
}

#[test]
fn measured_variable_height_changes_the_projected_extent() {
    let (mut doc, h, _) = setup(30, true);
    pump(&mut doc);
    let first = h.item_node(&doc, ItemId(1)).unwrap();
    doc.set_attribute(first, "class", "tall");
    crate::host::add_css("li.tall { min-height: 100px }");
    pump(&mut doc);
    let d = doc.inner.borrow();
    let source = d.trees[&h.node()].source.as_ref().unwrap();
    assert!(source.measurements[&ItemId(1)] >= 100.0);
    assert!(source.logical_height > 30.0 * 24.0 + 70.0);
}

#[test]
fn real_editor_rejection_preserves_draft_then_acceptance_updates_the_item() {
    let (mut doc, h, model) = setup(20, true);
    pump(&mut doc);
    let item = h.item_node(&doc, ItemId(1)).unwrap();
    let editor = h.begin_edit(&mut doc, ItemId(1), ".").unwrap();
    pump(&mut doc);
    doc.set_attribute(editor, "value", "new name");
    model.borrow_mut().reject = true;
    h.commit_edit(&mut doc, ItemId(1)).unwrap();
    pump(&mut doc);
    assert_eq!(h.edit_status(&doc, ItemId(1)), Some(EditStatus::Rejected));
    assert_eq!(doc.dom().get_attribute(editor, "value"), Some("new name"));
    assert_eq!(
        doc.dom().get_attribute(editor, "aria-invalid"),
        Some("true")
    );
    assert_eq!(h.item_node(&doc, ItemId(1)), Some(item));
    model.borrow_mut().reject = false;
    h.commit_edit(&mut doc, ItemId(1)).unwrap();
    pump(&mut doc);
    assert_eq!(h.edit_status(&doc, ItemId(1)), None);
    assert!(doc.dom().get(editor).is_none());
    assert!(doc.dom().text_content(item).contains("new name"));
}

#[test]
fn composition_and_open_edits_defer_cache_refresh_and_source_replacement() {
    let (mut doc, h, model) = setup(20, true);
    pump(&mut doc);
    let editor = h.begin_edit(&mut doc, ItemId(1), ".").unwrap();
    pump(&mut doc);
    doc.composition(crate::events::Composition::Start);
    assert_eq!(h.edit_status(&doc, ItemId(1)), Some(EditStatus::Composing));
    assert!(h.commit_edit(&mut doc, ItemId(1)).is_err());
    assert!(doc.detach_tree_source(h.node()).is_err());
    let before = model.borrow().requests.len();
    h.invalidate_children(&mut doc, Parent::Root).unwrap();
    pump(&mut doc);
    assert_eq!(model.borrow().requests.len(), before);
    assert_eq!(doc.focused(), Some(editor));
    doc.composition(crate::events::Composition::End);
    h.cancel_edit(&mut doc, ItemId(1)).unwrap();
    pump(&mut doc);
    assert!(model.borrow().requests.len() > before);
}
