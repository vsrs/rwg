//! A downstream control implements the same hooks in every feature set.
use std::cell::Cell;
use std::rc::Rc;

use rwg_dom::{Dom, NodeId};
use rwg_engine::behavior::BehaviorFrameCtx;
use rwg_engine::{Behavior, BehaviorCtx, Describe, Document, FieldText};

struct ExternalControl {
    wanted: Rc<Cell<bool>>,
    read: Rc<Cell<bool>>,
    selected: Rc<Cell<Option<(usize, usize)>>>,
}

// Deliberately no cfg attributes on this implementation or its dependencies.
impl Behavior for ExternalControl {
    fn describe(&self, _: NodeId) -> Option<Describe> {
        Some(Describe {
            role: Some("textbox"),
            label: Some("External editor".into()),
            ..Default::default()
        })
    }

    fn field_text(&self, _: NodeId, _: &Dom) -> Option<FieldText> {
        self.read.set(true);
        Some(FieldText {
            text: "hello".into(),
            ..Default::default()
        })
    }

    fn select_text(&mut self, _: NodeId, a: usize, b: usize, _: &mut BehaviorCtx<'_>) -> bool {
        self.selected.set(Some((a, b)));
        true
    }

    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.wanted.set(ctx.accessibility_wanted());
    }
}

#[test]
fn downstream_accessibility_hooks_need_no_forwarded_feature() {
    let wanted = Rc::new(Cell::new(false));
    let read = Rc::new(Cell::new(false));
    let selected = Rc::new(Cell::new(None));
    let copy = wanted.clone();
    let copy_read = read.clone();
    let copy_selected = selected.clone();
    let mut doc = Document::new();
    doc.register_behavior("external", move |_| ExternalControl {
        wanted: copy.clone(),
        read: copy_read.clone(),
        selected: copy_selected.clone(),
    });
    doc.load_html("<div style='behavior: external; width: 100px; height: 30px'></div>");
    doc.set_viewport(rwg_geom::Size::new(300.0, 200.0));
    doc.pump(&mut rwg_layout::CrudeText);
    assert!(!wanted.get());
    assert!(!read.get());
    assert_eq!(selected.get(), None);
    #[cfg(feature = "a11y")]
    {
        let tree = doc.accessibility_tree(1.0);
        let (id, editor) = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("External editor"))
            .unwrap();
        assert!(read.get());
        let run = editor.children()[0];
        let pos = |i| accesskit::TextPosition {
            node: run,
            character_index: i,
        };
        assert!(doc.accessibility_action(&accesskit::ActionRequest {
            action: accesskit::Action::SetTextSelection,
            target_tree: accesskit::TreeId::ROOT,
            target_node: *id,
            data: Some(accesskit::ActionData::SetTextSelection(
                accesskit::TextSelection {
                    anchor: pos(1),
                    focus: pos(4),
                }
            )),
        }));
        assert_eq!(selected.get(), Some((1, 4)));
        doc.pump(&mut rwg_layout::CrudeText);
        assert!(wanted.get());
    }
}
