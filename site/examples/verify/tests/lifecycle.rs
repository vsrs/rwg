#[path = "../src/guide_lifecycle.rs"]
mod guide_lifecycle;

use rwg::dom::NodeId;
use rwg::events::EventKind;
use rwg::{Behavior, BehaviorCtx, Document, Size};
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn load_runs_scripts_after_complete_parse_and_pump_builds_frame() {
    let mut document = guide_lifecycle::load();
    assert_eq!(document.eval_script("sawLaterMarkup").unwrap(), "true");
    assert_eq!(
        document.eval_script("lifecycleTrace").unwrap(),
        "[\"first-script\",\"last-script\"]"
    );
    let node = document.query("#later").unwrap();
    assert!(document.box_of(node).is_none());
    assert!(document.needs_pump());
    assert!(guide_lifecycle::build_frame(&mut document));
    assert_eq!(
        document.eval_script("lifecycleTrace").unwrap(),
        "[\"first-script\",\"last-script\",\"microtask\"]"
    );
    assert_eq!(document.box_of(node).unwrap().w, 120.0);
    assert!(!document.display_list().is_empty());
}

#[test]
fn activation_is_a_change_notification_not_a_document_ready_event() {
    let mut document = guide_lifecycle::load();
    guide_lifecycle::build_frame(&mut document);
    document.eval_script("lifecycleTrace = []").unwrap();
    assert!(document.set_window_active(false));
    assert!(!document.set_window_active(false));
    assert!(document.set_window_active(true));
    assert_eq!(
        document.eval_script("lifecycleTrace").unwrap(),
        "[\"deactivate\",\"activate\"]"
    );
}

struct Probe(Rc<RefCell<Vec<&'static str>>>);
impl Behavior for Probe {
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        assert!(ctx.layout_rect(node).is_none());
        self.0.borrow_mut().push("attached");
    }
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        assert!(ctx.content_box().is_some());
        self.0.borrow_mut().push("frame");
    }
    fn paint(&self, _: &mut BehaviorPaintCtx<'_>) {
        self.0.borrow_mut().push("paint");
    }
    fn detached(&mut self, _: NodeId, _: &mut BehaviorCtx<'_>) {
        self.0.borrow_mut().push("detached");
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        self.0.borrow_mut().push("drop");
    }
}

#[test]
fn native_attachment_precedes_layout_and_reload_detaches_before_drop() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let capture = log.clone();
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    document.register_behavior("probe", move |_| Probe(capture.clone()));
    document.load_html(
        "<div style='behavior:probe;width:100px;height:30px'></div>",
    );
    assert!(log.borrow().is_empty());
    document.pump(&mut rwg::CrudeText);
    assert_eq!(log.borrow().as_slice(), &["attached", "frame", "paint"]);
    document.load_html("<p>Replacement page</p>");
    assert_eq!(
        log.borrow().as_slice(),
        &["attached", "frame", "paint", "detached", "drop"]
    );
}

#[test]
fn reload_preserves_remote_but_resets_script_state_and_listeners() {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    document.load_html("<button id=button>Old</button><script>globalThis.kept=41; globalThis.timerRan=false; setTimeout(()=>{timerRan=true},0);</script>");
    let calls = Rc::new(Cell::new(0));
    let capture = calls.clone();
    document.on(
        document.query("#button").unwrap(),
        EventKind::Click,
        move |_, _| capture.set(capture.get() + 1),
    );
    let remote = document.remote();
    document.load_html(
        "<button id=button>New</button><script>globalThis.fresh = typeof kept === 'undefined' && typeof timerRan === 'undefined';</script>",
    );
    assert!(remote.is_alive());
    assert!(remote.post(|document| {
        if let Some(node) = document.query("#button") {
            document.set_text(node, "Remote after reload");
        }
    }));
    document.pump(&mut rwg::CrudeText);
    document.dispatch_dom_event(
        document.query("#button").unwrap(),
        EventKind::Click,
    );
    assert_eq!(calls.get(), 0);
    assert_eq!(document.eval_script("fresh").unwrap(), "true");
    assert_eq!(document.eval_script("typeof timerRan === 'undefined'").unwrap(), "true");
    assert_eq!(
        document
            .dom()
            .text_content(document.query("#button").unwrap()),
        "Remote after reload"
    );
}

#[test]
fn document_ready_is_posted_but_browser_load_is_absent_and_script_errors_continue()
{
    let mut document = Document::new();
    document.load_html("<script>globalThis.loads=0; document.addEventListener('DOMContentLoaded',()=>loads++); window.addEventListener('load',()=>loads++); throw new Error('test load exception');</script><script>globalThis.laterScriptRan=true;</script>");
    document.pump(&mut rwg::CrudeText);
    assert_eq!(document.eval_script("loads").unwrap(), "1");
    assert_eq!(document.eval_script("laterScriptRan").unwrap(), "true");
}
