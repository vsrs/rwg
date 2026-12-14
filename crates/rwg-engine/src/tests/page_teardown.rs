//! Whole-page teardown must complete mounted behavior lifetimes.

use super::*;
use std::cell::Cell;

struct Subscription {
    live: Rc<Cell<usize>>,
    detached: Rc<Cell<usize>>,
    posted: Rc<Cell<usize>>,
}

impl Behavior for Subscription {
    fn attached(&mut self, _: NodeId, _: &mut BehaviorCtx<'_>) {
        self.live.set(self.live.get() + 1);
    }
    fn detached(&mut self, _: NodeId, ctx: &mut BehaviorCtx<'_>) {
        self.live.set(self.live.get() - 1);
        self.detached.set(self.detached.get() + 1);
        let posted = self.posted.clone();
        ctx.post(move |_| posted.set(posted.get() + 1));
    }
}

type NativePage = (Document, Rc<Cell<usize>>, Rc<Cell<usize>>, Rc<Cell<usize>>);

fn native_page() -> NativePage {
    let live = Rc::new(Cell::new(0));
    let detached = Rc::new(Cell::new(0));
    let posted = Rc::new(Cell::new(0));
    let mut doc = Document::new();
    let (l, d, p) = (live.clone(), detached.clone(), posted.clone());
    doc.register_behavior("subscription", move |_| Subscription {
        live: l.clone(),
        detached: d.clone(),
        posted: p.clone(),
    });
    doc.load_html("<style>#owned{behavior:subscription}</style><div id=owned></div>");
    settle(&mut doc);
    assert_eq!(live.get(), 1);
    (doc, live, detached, posted)
}

fn settle(doc: &mut Document) {
    for _ in 0..4 {
        doc.pump(&mut m());
    }
    assert!(!doc.has_pending_work());
}

#[test]
fn page_teardown_replacement_releases_native_external_subscription() {
    let (mut doc, live, detached, posted) = native_page();
    doc.load_html("<p id=new>new</p>");
    assert_eq!(live.get(), 0, "external subscription outlived the old page");
    assert_eq!((detached.get(), posted.get()), (1, 1));
    settle(&mut doc);
    assert!(doc.query("#new").is_some());
}

#[test]
fn page_teardown_finish_unload_is_synchronous_and_idempotent() {
    let (mut doc, live, detached, posted) = native_page();
    doc.finish_unload(UnloadReason::Code);
    doc.finish_unload(UnloadReason::Code);
    assert_eq!((live.get(), detached.get(), posted.get()), (0, 1, 1));
    assert!(doc.inner.borrow().behaviors.is_empty());
    doc.load_html("<p>next</p>");
    assert_eq!(detached.get(), 1);
}

#[test]
fn page_teardown_veto_keeps_the_current_behavior_lifetime() {
    let (mut doc, live, detached, _) = native_page();
    doc.on(doc.document(), EventKind::DocumentCloseRequest, |_, e| {
        e.prevent_default();
    });
    assert!(!doc.request_load_html("<p>rejected</p>"));
    assert_eq!((live.get(), detached.get()), (1, 0));
    assert!(doc.query("#owned").is_some());
}

#[test]
fn page_teardown_already_removed_behavior_is_not_detached_again() {
    let (mut doc, live, detached, posted) = native_page();
    doc.remove(doc.query("#owned").unwrap());
    doc.load_html("<p>next</p>");
    assert_eq!((live.get(), detached.get(), posted.get()), (0, 1, 1));
}

#[test]
fn page_teardown_manual_dom_finishes_mounted_behaviors_without_a_load_event() {
    struct Manual(Rc<Cell<usize>>);
    impl Behavior for Manual {
        fn detached(&mut self, _: NodeId, _: &mut BehaviorCtx<'_>) {
            self.0.set(self.0.get() + 1);
        }
    }
    let count = Rc::new(Cell::new(0));
    let mut doc = Document::new();
    let value = count.clone();
    doc.register_behavior("manual", move |_| Manual(value.clone()));
    doc.set_inner_html(
        doc.document(),
        "<div id=manual style='behavior:manual'></div>",
    );
    settle(&mut doc);
    assert!(!doc.behaviors_of(doc.query("#manual").unwrap()).is_empty());
    doc.finish_unload(UnloadReason::Code);
    assert_eq!(count.get(), 1);
}

#[test]
fn page_teardown_navigation_from_unload_completes_the_old_lifetime() {
    let (mut doc, live, detached, posted) = native_page();
    doc.on(doc.document(), EventKind::DocumentUnload, |ctx, _| {
        ctx.d.deferred.push(crate::behavior::DeferredAction {
            is_default_action: false,
            run: Box::new(|doc| doc.load_html("<p id=new>newest</p>")),
        });
    });
    doc.load_html("<p id=outer>superseded</p>");
    assert!(doc.query("#new").is_some());
    assert!(doc.query("#outer").is_none());
    assert_eq!((live.get(), detached.get(), posted.get()), (0, 1, 1));
}

#[test]
fn page_teardown_pending_window_close_finishes_native_resources() {
    let live = Rc::new(Cell::new(0));
    let detached = Rc::new(Cell::new(0));
    let posted = Rc::new(Cell::new(0));
    let (l, d, p) = (live.clone(), detached.clone(), posted.clone());
    let window = crate::Window::builder()
        .html("<style>div{behavior:subscription}</style><div>owned</div>")
        .on_ready(move |_, doc| {
            doc.register_behavior("subscription", move |_| Subscription {
                live: l.clone(),
                detached: d.clone(),
                posted: p.clone(),
            });
        })
        .open();
    window.with_document(settle).unwrap();
    assert_eq!(live.get(), 1);
    window.close();
    assert_eq!((live.get(), detached.get(), posted.get()), (0, 1, 1));
}

#[test]
fn page_teardown_nested_load_preserves_the_newer_base_url() {
    let (mut doc, live, _, _) = native_page();
    doc.on(doc.document(), EventKind::DocumentUnload, |ctx, _| {
        ctx.d.deferred.push(crate::behavior::DeferredAction {
            is_default_action: false,
            run: Box::new(|doc| {
                doc.load_html_with_base("<p id=new>newest</p>", Url::parse("app:///new/").unwrap())
            }),
        });
    });
    doc.load_html_with_base(
        "<p id=outer>old request</p>",
        Url::parse("app:///old/").unwrap(),
    );
    assert!(doc.query("#new").is_some());
    assert_eq!(doc.base_url().unwrap().as_str(), "app:///new/");
    assert_eq!(live.get(), 0);
}

#[cfg(feature = "script")]
fn js(doc: &mut Document, source: &str) -> String {
    doc.eval_script(source).unwrap()
}

#[cfg(feature = "script")]
fn script_page() -> (Document, Rc<RefCell<Vec<String>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let recorded = events.clone();
    crate::host::expose("recordTeardown", move |_, args| {
        recorded.borrow_mut().push(args[0].to_string());
        Ok(rwg_value::Value::Undefined)
    })
    .unwrap();
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.trace=[];globalThis.renders=0;globalThis.work=0;
      class Owned extends Element {
        attached(){this.label=this.id;this.listener=window.on('external',()=>{work++;recordTeardown('work')})}
        render(){renders++;recordTeardown('render');return <b>old</b>}
        detached(){
          trace.push(this.label); recordTeardown(this.label);
          window.off(this.listener);
          this.componentUpdate();
          if(this.label==='a') document.querySelector('#b')?.remove();
          if(this.label==='a') throw Error('cleanup failed');
        }
      }
      window.on('unload',()=>{trace.push('unload');recordTeardown('unload')});
    </script><owned id=a></owned><owned id=b></owned>"#,
    );
    settle(&mut doc);
    assert!(doc.component_failures().is_empty());
    assert_eq!(js(&mut doc, "renders"), "2");
    (doc, events)
}

#[cfg(feature = "script")]
#[test]
fn page_teardown_script_hooks_run_once_before_subscriptions_are_cleared() {
    let (mut doc, events) = script_page();
    js(
        &mut doc,
        "globalThis.saved=document.querySelector('#a');saved.componentUpdate()",
    );
    doc.load_html("<p id=new>new</p>");
    assert_eq!(events.borrow()[2], "unload");
    assert_eq!(cleanup_events(&events), ["a", "b"]);
    settle(&mut doc);
    assert_eq!(events.borrow().iter().filter(|s| *s == "render").count(), 2);
    assert_eq!(doc.script_listener_count(), 0);
    js(
        &mut doc,
        "document.body.dispatchEvent(new Event('external'))",
    );
    settle(&mut doc);
    assert_eq!(events.borrow().iter().filter(|s| *s == "render").count(), 2);
    assert!(!events.borrow().iter().any(|s| s == "work"));
    assert_eq!(js(&mut doc, "typeof saved"), "\"undefined\"");
    assert_eq!(doc.dom().text_content(doc.query("#new").unwrap()), "new");
}

#[cfg(feature = "script")]
#[test]
fn page_teardown_unload_removal_and_pending_detach_are_delivered_once() {
    let (mut doc, events) = script_page();
    js(&mut doc, "document.querySelector('#a').remove()");
    doc.load_html("<p>new</p>");
    assert_eq!(cleanup_events(&events), ["a", "b"]);
}

#[cfg(feature = "script")]
#[test]
fn page_teardown_partial_mounts_release_resources_and_unmounted_hosts_do_not_detach() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let recorded = events.clone();
    crate::host::expose("recordDetached", move |_, args| {
        recorded.borrow_mut().push(args[0].to_string());
        Ok(rwg_value::Value::Undefined)
    })
    .unwrap();
    let mut doc = Document::new();
    doc.load_html(
        r#"<script>
      globalThis.detached=0;globalThis.pendingDetached=0;
      class Partial extends Element {
        attached(){throw Error('mount failed')}
        detached(){detached++;recordDetached('partial')}
      }
      class Pending extends Element {detached(){pendingDetached++;recordDetached('pending')}}
    </script><partial></partial><div id=root></div>"#,
    );
    settle(&mut doc);
    assert_eq!(doc.component_failures().len(), 1);
    js(
        &mut doc,
        "document.querySelector('#root').patch(<Pending/>)",
    );
    doc.finish_unload(UnloadReason::Code);
    assert!(doc.component_failures().is_empty());
    doc.load_html("<p>new</p>");
    assert_eq!(*events.borrow(), ["partial"]);
}

#[cfg(feature = "script")]
#[test]
fn page_teardown_repeated_finish_and_replacement_do_not_repeat_script_hooks() {
    let (mut doc, events) = script_page();
    doc.finish_unload(UnloadReason::Code);
    doc.finish_unload(UnloadReason::Code);
    doc.load_html("<p>new</p>");
    assert_eq!(cleanup_events(&events), ["a", "b"]);
}

struct NavigateOnDetach;
impl Behavior for NavigateOnDetach {
    fn detached(&mut self, _: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.post(|doc| doc.load_html("<p id=new>newest</p>"));
        ctx.post(|doc| {
            if let Some(n) = doc.query("#new") {
                doc.set_attribute(n, "stale", "yes");
            }
        });
    }
}

#[test]
fn page_teardown_nested_load_wins_and_old_deferred_actions_do_not_touch_it() {
    let mut doc = Document::new();
    doc.register_behavior("navigate", |_| NavigateOnDetach);
    doc.load_html("<style>div{behavior:navigate}</style><div>old</div>");
    settle(&mut doc);
    doc.load_html("<p id=outer>superseded</p>");
    assert!(doc.query("#outer").is_none());
    let newest = doc.query("#new").expect("detach requested a newer page");
    assert_eq!(doc.dom().get_attribute(newest, "stale"), None);
}

#[test]
fn page_teardown_old_event_cancellation_does_not_cancel_new_page_default_actions() {
    let mut doc = Document::new();
    doc.load_html("<p>old</p>");
    let ran = Rc::new(Cell::new(false));
    let result = ran.clone();
    doc.inner
        .borrow_mut()
        .deferred
        .push(crate::behavior::DeferredAction {
            is_default_action: false,
            run: Box::new(move |doc| {
                doc.load_html("<p id=new>new</p>");
                doc.inner
                    .borrow_mut()
                    .deferred
                    .push(crate::behavior::DeferredAction {
                        is_default_action: true,
                        run: Box::new(move |_| result.set(true)),
                    });
            }),
        });
    doc.drain_deferred(true);
    assert!(ran.get(), "the old event's cancellation crossed navigation");
}

#[cfg(feature = "script")]
#[test]
fn page_teardown_nested_navigation_cannot_skip_other_script_cleanup() {
    let (mut doc, events) = script_page();
    doc.register_behavior("navigate", |_| NavigateOnDetach);
    doc.set_attribute(doc.query("#a").unwrap(), "style", "behavior:navigate");
    settle(&mut doc);
    doc.load_html("<p id=outer>superseded</p>");
    assert!(doc.query("#new").is_some());
    assert_eq!(cleanup_events(&events), ["a", "b"]);
    assert_eq!(doc.script_listener_count(), 0);
}

#[cfg(feature = "script")]
fn cleanup_events(events: &Rc<RefCell<Vec<String>>>) -> Vec<String> {
    let mut result = events
        .borrow()
        .iter()
        .filter(|s| *s != "render" && *s != "unload")
        .cloned()
        .collect::<Vec<_>>();
    result.sort();
    result
}
