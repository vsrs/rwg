//! Tests of the behavior machinery: attaching, detaching, registration.

use super::*;
use crate::Document;
use std::cell::RefCell;

/// Records every lifecycle call into a shared log.
struct Spy(Rc<RefCell<Vec<String>>>);

impl Behavior for Spy {
    fn attached(&mut self, _n: NodeId, _c: &mut BehaviorCtx<'_>) {
        self.0.borrow_mut().push("attached".into());
    }
    fn detached(&mut self, _n: NodeId, _c: &mut BehaviorCtx<'_>) {
        self.0.borrow_mut().push("detached".into());
    }
    fn on_event(&mut self, _n: NodeId, e: &mut Event, _c: &mut BehaviorCtx<'_>) {
        self.0.borrow_mut().push(format!("event:{}", e.type_()));
    }
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click)
    }
}

fn doc_with_spy(log: Rc<RefCell<Vec<String>>>, css: &str) -> (Document, NodeId) {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.register_behavior("spy", move |_n| Spy(log.clone()));
    d.load_html(&format!(
        "<style>{css}</style><div id=a style='width:40px;height:40px'></div>"
    ));
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    (d, a)
}

#[test]
fn behavior_attaches_from_css_and_sees_events() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut d, a) = doc_with_spy(log.clone(), "#a { behavior: spy }");
    assert_eq!(d.behaviors_of(a), vec!["spy"]);
    assert_eq!(*log.borrow(), vec!["attached"]);

    // wanted event reaches the behavior; unwanted one is filtered out
    d.dispatch_dom_event(a, EventKind::MouseDown);
    d.dispatch_dom_event(a, EventKind::Click);
    assert_eq!(*log.borrow(), vec!["attached", "event:click"]);
}

#[test]
fn behavior_detaches_when_the_rule_stops_matching() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut d, a) = doc_with_spy(log.clone(), "#a:checked { behavior: spy }");
    assert!(d.behaviors_of(a).is_empty());

    d.set_state(a, StateKind::Checked, true);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.behaviors_of(a), vec!["spy"]);
    assert_eq!(*log.borrow(), vec!["attached"]);

    d.set_state(a, StateKind::Checked, false);
    d.pump(&mut crate::CrudeText);
    assert!(d.behaviors_of(a).is_empty());
    assert_eq!(*log.borrow(), vec!["attached", "detached"]);
}

/// One of two behaviors leaves the element's `behavior:` list: only it
/// detaches; the one still wanted keeps its instance (no re-attach).
#[test]
fn a_partial_behavior_list_change_detaches_only_what_left() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l2 = Rc::new(RefCell::new(Vec::new()));
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    let l = log.clone();
    d.register_behavior("spy", move |_n| Spy(l.clone()));
    let l = l2.clone();
    d.register_behavior("spy2", move |_n| Spy(l.clone()));
    d.load_html(
        "<style>#a { behavior: spy spy2 } #a:checked { behavior: spy }</style>             <div id=a style='width:40px;height:40px'></div>",
    );
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    assert_eq!(d.behaviors_of(a), vec!["spy", "spy2"]);

    d.set_state(a, StateKind::Checked, true);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.behaviors_of(a), vec!["spy"]);
    assert_eq!(*log.borrow(), vec!["attached"], "kept, not re-attached");
    assert_eq!(*l2.borrow(), vec!["attached", "detached"]);

    // and an invoke on a node that's gone is unanswered, not a panic
    let body = d.body();
    d.set_inner_html(body, "");
    d.pump(&mut crate::CrudeText);
    let r = d.inner.borrow_mut().behavior_invoke(a, "anything", &[]);
    assert_eq!(r, None);
}

#[test]
fn behavior_reconcile_applies_a_pure_order_change() {
    use rwg_value::Value;

    struct Named(&'static str);
    impl Behavior for Named {
        fn invoke(
            &mut self,
            _node: NodeId,
            method: &str,
            _args: &[Value],
            _ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Result<Value, String>> {
            (method == "winner").then(|| Ok(Value::string(self.0)))
        }
    }

    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.register_behavior("first", |_n| Named("first"));
    d.register_behavior("second", |_n| Named("second"));
    d.load_html(
        "<style>.ab{behavior:first second}.ba{behavior:second first}</style>\
         <div id=a class=ab></div>",
    );
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    assert_eq!(d.behaviors_of(a), ["first", "second"]);
    assert_eq!(
        d.invoke(a, "winner", &[]).unwrap().unwrap(),
        Value::string("first")
    );

    d.set_attribute(a, "class", "ba");
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.behaviors_of(a), ["second", "first"]);
    assert_eq!(
        d.invoke(a, "winner", &[]).unwrap().unwrap(),
        Value::string("second"),
        "the first behavior in the new CSS order must answer"
    );
}

/// `attach_behavior` after the document is styled attaches at once,
/// without waiting for the matching element to restyle.
#[test]
fn attach_behavior_after_load_attaches_immediately() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<div id=a style='width:40px;height:40px'></div>");
    d.pump(&mut crate::CrudeText);
    d.attach_behavior("#a", move |_n| Spy(l.clone())).unwrap();
    let a = d.query("#a").unwrap();
    assert_eq!(d.behaviors_of(a), vec!["@#a"]);
    assert_eq!(*log.borrow(), vec!["attached"]);
}

/// A behavior that dirties the tree on every frame can't spin the pump:
/// it stops after `MAX_PUMP_PASSES` and says so through diagnostics.
/// A frame hook that changes the DOM directly: the change is the next
/// pass's work, in the same pump (frame.md section 8) - its dirty flags used
/// to be cleared after paint, losing it.
#[test]
fn a_dom_change_from_a_frame_hook_is_restyled_in_the_same_pump() {
    struct Marker(bool);
    impl Behavior for Marker {
        fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
            if !self.0 {
                self.0 = true;
                let node = ctx.node;
                ctx.set_attribute(node, "data-x", "1");
                ctx.set_state(node, State::custom("flagged"), true);
            }
        }
    }
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.register_behavior("marker", |_n| Marker(false));
    d.load_html(
        "<style>div{behavior:marker;height:5px;width:10px} div[data-x]{width:50px}              div:flagged{height:7px}</style><div id=m></div>",
    );
    d.pump(&mut crate::CrudeText);
    let m = d.query("#m").unwrap();
    assert_eq!(d.box_of(m).unwrap().w, 50.0, "restyled and laid out");
    assert_eq!(d.box_of(m).unwrap().h, 7.0, "a state set from the hook too");
    assert!(!d.needs_pump(), "and settled");
}

#[test]
fn a_pump_that_never_settles_is_bounded_and_diagnosed() {
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    struct Restless(Rc<Cell<u32>>);
    impl Behavior for Restless {
        fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
            // every frame queues another mutation, run after the pass
            // cleared its dirt - so there is always more work
            let n = self.0.get() + 1;
            self.0.set(n);
            let node = ctx.node;
            ctx.d.deferred.push(DeferredAction {
                is_default_action: false,
                run: Box::new(move |doc| doc.set_attribute(node, "data-t", &n.to_string())),
            });
        }
    }
    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    let frames = Rc::new(Cell::new(0));
    let f = frames.clone();
    d.register_behavior("restless", move |_n| Restless(f.clone()));
    d.load_html("<div style='behavior: restless'></div>");
    d.pump(&mut crate::CrudeText);
    assert_eq!(frames.get(), crate::MAX_PUMP_PASSES, "bounded");
    assert!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.target == "engine.pump"),
        "diagnosed"
    );
}

/// A behavior's empty tooltip suppresses an inherited `title` (HTML's
/// `title=""` rule, for a control part).
#[test]
fn an_empty_behavior_tooltip_suppresses_the_inherited_title() {
    struct Quiet;
    impl Behavior for Quiet {
        fn tooltip_at(&self, _n: NodeId, p: Point) -> Option<TooltipHit> {
            Some(TooltipHit {
                text: String::new(),
                region: Rect::new(p.x, p.y, 1.0, 1.0),
            })
        }
    }
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.register_behavior("quiet", |_n| Quiet);
    d.load_html(
        "<div title=outer><div style='behavior: quiet; width:40px; height:40px'></div></div>",
    );
    d.pump(&mut crate::CrudeText);
    d.pointer_moved(Point::new(5.0, 5.0), Default::default(), 0);
    assert_eq!(d.tooltip(), None);
}

#[test]
fn class_change_preserves_parent_control_repaint() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let (mut doc, parent) = doc_with_spy(log, "#a { behavior: spy }");
    doc.set_inner_html(parent, "<span>child</span>");
    doc.pump(&mut crate::CrudeText);
    let child = doc.query("span").unwrap();
    doc.set_attribute(child, "class", "hot");
    assert_eq!(doc.inner.borrow().restyle_roots(), [parent]);
    assert!(doc.pump_timed(&mut crate::CrudeText).changed);
}

#[test]
fn sibling_behavior_tracks_class_changes_without_a_css_rule() {
    let mut doc = Document::new();
    doc.load_html("<div id=a></div><div id=b></div>");
    doc.pump(&mut crate::CrudeText);
    let log = Rc::new(RefCell::new(Vec::new()));
    let events = log.clone();
    doc.attach_behavior(".hot + div", move |_| Spy(events.clone()))
        .unwrap();
    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "class", "hot");
    doc.pump(&mut crate::CrudeText);
    doc.remove_attribute(a, "class");
    doc.pump(&mut crate::CrudeText);
    assert_eq!(*log.borrow(), vec!["attached", "detached"]);
}

#[test]
fn attach_behavior_by_selector_from_rust() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.attach_behavior("div:checked", move |_n| Spy(l.clone()))
        .unwrap();
    d.load_html("<div id=a style='width:40px;height:40px'></div><div id=b></div>");
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    let b = d.query("#b").unwrap();
    assert!(d.behaviors_of(a).is_empty());

    // selector starts matching -> attached
    d.set_state(a, StateKind::Checked, true);
    d.pump(&mut crate::CrudeText);
    assert_eq!(d.behaviors_of(a), vec!["@div:checked"]);
    assert!(d.behaviors_of(b).is_empty());
    assert_eq!(*log.borrow(), vec!["attached"]);

    // stops matching -> detached
    d.set_state(a, StateKind::Checked, false);
    d.pump(&mut crate::CrudeText);
    assert!(d.behaviors_of(a).is_empty());
    assert_eq!(*log.borrow(), vec!["attached", "detached"]);
}

#[test]
fn attach_behavior_rejects_a_bad_selector() {
    let mut d = Document::new();
    assert!(
        d.attach_behavior("div[", |_| -> crate::behavior::Hyperlink { unreachable!() })
            .is_err()
    );
}

#[test]
fn builtin_checkbox_is_attached_from_the_ua_sheet() {
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.load_html("<input id=c type=checkbox style='width:20px;height:20px'>");
    d.pump(&mut crate::CrudeText);
    let c = d.query("#c").unwrap();
    assert_eq!(d.behaviors_of(c), vec!["checkbox"]);

    // a click toggles :checked (via the behavior's post'ed set_checked)
    d.dispatch_dom_event(c, EventKind::Click);
    assert!(d.dom().has_state(c, StateKind::Checked));
    d.dispatch_dom_event(c, EventKind::Click);
    assert!(!d.dom().has_state(c, StateKind::Checked));
}

/// Exercises the wider `BehaviorCtx` surface.
struct Fat(Rc<RefCell<Vec<String>>>);

impl Behavior for Fat {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        // reads
        let _ = ctx.viewport();
        let _ = ctx.dom().get(node);
        let _ = ctx.layout_rect(node); // None before layout, Some after
        // writes
        ctx.set_attribute(node, "data-touched", "1");
        ctx.set_state(node, State::custom("primed"), true);
        ctx.request_relayout();
        ctx.request_repaint();
        ctx.post(|_doc| {});
        self.0.borrow_mut().push("attached".into());
    }
}

#[test]
fn behavior_ctx_full_surface() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(200.0, 200.0));
    d.register_behavior("fat", move |_n| Fat(l.clone()));
    d.load_html("<style>#a{behavior:fat;width:30px;height:30px}</style><div id=a></div>");
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    assert_eq!(*log.borrow(), vec!["attached"]);
    assert_eq!(d.dom().get_attribute(a, "data-touched"), Some("1"));
    assert!(d.dom().has_state(a, State::custom("primed")));
    // layout_rect resolves after a pump
    d.pump(&mut crate::CrudeText);
    d.set_state(a, State::custom("primed"), false);
    d.set_state(a, State::custom("primed"), true); // force another reconcile? no-op: same behavior
    assert_eq!(d.behaviors_of(a), vec!["fat"]);
}

#[test]
fn register_behavior_upgrades_existing_elements() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut d = Document::new();
    d.set_viewport(rwg_geom::Size::new(100.0, 100.0));
    d.load_html("<style>#a{behavior:late}</style><div id=a></div>");
    d.pump(&mut crate::CrudeText);
    let a = d.query("#a").unwrap();
    assert!(d.behaviors_of(a).is_empty()); // "late" not registered yet

    let l = log.clone();
    d.register_behavior("late", move |_n| Spy(l.clone()));
    // registered after styling -> immediate upgrade, no pump needed
    assert_eq!(d.behaviors_of(a), vec!["late"]);
    assert_eq!(*log.borrow(), vec!["attached"]);
}
