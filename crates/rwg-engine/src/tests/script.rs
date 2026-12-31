//! Engine tests: the script binding: DOM API, events, observers, timers, keys.

use super::*;

#[cfg(feature = "script")]
#[test]
fn script_manipulates_dom_and_repaints() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 120.0));
    doc.load_html(
        "<style>#t{width:60px;height:20px;background-color:#0a0}</style>\
         <div id=t>old</div>\
         <script>document.querySelector('#t').textContent = 'new-' + (1+1);</script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let t = doc.query("#t").unwrap();
    assert_eq!(doc.dom().text_content(t), "new-2");
}

#[cfg(feature = "script")]
#[test]
fn a_script_beforeinput_listener_sees_and_refuses_text() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 100.0));
    doc.load_html(
        "<input id=f><div id=log></div>\
         <script>
           document.querySelector('#f').on('beforeinput', e => {
             document.querySelector('#log').textContent += '[' + e.data + ']';
             if (e.data === 'x') e.preventDefault();
           });
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), true);
    doc.text_input("a\"b");
    doc.text_input("x");
    doc.pump(&mut mm);
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("a\"b"));
    let log = doc.query("#log").unwrap();
    assert_eq!(doc.dom().text_content(log), "[a\"b][x]");
}

/// Scripts see what browsers show (ADR-0091): `e.inputType`, `e.data`
/// (`null` for a deletion), `e.clipboardData` in `copy` / `paste`, and a
/// key's `e.key` on the event itself.
#[cfg(feature = "script")]
#[test]
fn a_script_sees_input_type_and_clipboard_data() {
    use crate::events::Modifiers;
    let ctrl = Modifiers {
        ctrl: true,
        ..Default::default()
    };
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<input id=f value='1 2'><div id=log></div>\
         <script>
           const f = document.querySelector('#f');
           const log = s => document.querySelector('#log').textContent += s + ';';
           f.on('keydown', e => log('key ' + e.key));
           f.on('beforeinput', e => log(e.inputType + ' ' + JSON.stringify(e.data)));
           f.on('copy', e => {
             e.clipboardData.setData('text/plain', f.value.replace(/ /g, ''));
             e.preventDefault();
           });
           f.on('paste', e => {
             const t = e.clipboardData.getData('text/plain');
             log('paste ' + t + ' ' + e.clipboardData.types.join());
             if (t === 'no') e.preventDefault();
           });
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), true);

    doc.key_down(
        NamedKey::Backspace,
        Code::Backspace,
        Modifiers::default(),
        false,
    );
    doc.key_down('c', Code::KeyC, ctrl, false);
    assert_eq!(
        doc.with_clipboard(|c| c.text().unwrap()).as_deref(),
        Some("1")
    );
    doc.with_clipboard(|c| c.set_text("no").unwrap());
    doc.key_down('v', Code::KeyV, ctrl, false);
    doc.with_clipboard(|c| c.set_text("9").unwrap());
    doc.key_down('v', Code::KeyV, ctrl, false);
    doc.pump(&mut mm);
    assert_eq!(doc.dom().get_attribute(f, "value"), Some("1 9"));
    let log = doc.query("#log").unwrap();
    assert_eq!(
        doc.dom().text_content(log),
        "key Backspace;deleteContentBackward null;key c;\
         key v;paste no text/plain;\
         key v;paste 9 text/plain;insertFromPaste \"9\";"
    );
}

#[cfg(feature = "script")]
#[test]
fn script_click_listener_toggles_class_and_reflows() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<style>#b{width:40px;height:40px} #b.on{background-color:#f00}</style>\
         <div id=b></div>\
         <script>
           document.querySelector('#b').on('click', e => {
             e.currentTarget.classList.toggle('on');
           });
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let b = doc.query("#b").unwrap();
    assert!(doc.computed_style(b).unwrap().background_color.a == 0);

    assert!(!doc.dispatch_dom_event(b, EventKind::Click));
    assert!(doc.pump(&mut mm));
    assert_eq!(
        doc.computed_style(b).unwrap().background_color,
        rwg_value::Color::rgb(255, 0, 0)
    );

    doc.dispatch_dom_event(b, EventKind::Click);
    doc.pump(&mut mm);
    assert_eq!(doc.computed_style(b).unwrap().background_color.a, 0);
}

#[cfg(feature = "script")]
#[test]
fn script_stop_propagation_halts_native_bubble_walk() {
    use std::cell::Cell;
    use std::rc::Rc;

    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html(
        "<div id=outer><div id=inner></div></div>\
         <script>
           document.querySelector('#inner').on('click', e => e.stopPropagation());
         </script>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let outer = doc.query("#outer").unwrap();
    let inner = doc.query("#inner").unwrap();

    let reached_outer = Rc::new(Cell::new(false));
    let ro = reached_outer.clone();
    doc.on(outer, EventKind::Click, move |_, _| ro.set(true));

    // click on #inner: its JS listener stops propagation, so the native
    // bubble-phase listener on #outer must never run (ADR-0030 follow-up).
    doc.dispatch_event(crate::events::Event::new(EventKind::Click, inner));
    assert!(!reached_outer.get());
}

#[cfg(feature = "script")]
#[test]
fn eval_script_returns_value() {
    let mut doc = Document::new();
    doc.load_html("<div id=x></div>");
    assert_eq!(doc.eval_script("2 ** 8").unwrap(), "256");
    assert_eq!(
        doc.eval_script("document.querySelector('#x').tagName")
            .unwrap(),
        "\"div\""
    );
}

/// `$` / `$$` on the global, the document and an element (an element's
/// search stays inside it); a page's own `const $` shadows the global one
/// without an error (ADR-0104).
#[cfg(feature = "script")]
#[test]
fn script_dollar_shorthands() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<div id=a><span class=item>1</span><span class=item>2</span></div>         <span class=item>3</span>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    assert_eq!(eval(&mut doc, "$('.item').textContent"), "\"1\"");
    assert_eq!(eval(&mut doc, "$('#nope')"), "null");
    assert_eq!(
        eval(&mut doc, "$$('.item').map(el => el.textContent).join()"),
        "\"1,2,3\""
    );
    assert_eq!(eval(&mut doc, "document.$$('.item').length"), "3");
    assert_eq!(eval(&mut doc, "document.$('#a') === $('#a')"), "true");
    assert_eq!(eval(&mut doc, "$('#a').$$('.item').length"), "2");
    assert_eq!(
        eval(&mut doc, "$('#a').$('.item:last-child').textContent"),
        "\"2\""
    );

    // a page's own `$` (by id, as in examples/anim)
    let mut doc = Document::new();
    doc.load_html(
        "<div id=a>x</div><div id=log></div>         <script>const $ = id => document.querySelector('#' + id);         $('log').textContent = $('a').textContent + $$('div').length;</script>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.dom().text_content(doc.query("#log").unwrap()), "x2");
}

#[cfg(feature = "script")]
#[test]
fn script_binding_host_surface() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<div id=root class='a b'><span class=item>1</span><span class=item>2</span>\
         <span class=item>3</span></div>",
    );
    doc.pump(&mut m());

    // querySelectorAll / classList / closest / matches / parent / children
    assert_eq!(
        doc.eval_script("document.querySelectorAll('.item').length")
            .unwrap(),
        "3"
    );
    assert_eq!(
        doc.eval_script("document.querySelector('#root').classList.length")
            .unwrap(),
        "2"
    );
    assert_eq!(
        doc.eval_script(
            "const s = document.querySelector('.item'); \
             s.closest('#root').id"
        )
        .unwrap(),
        "\"root\""
    );
    assert_eq!(
        doc.eval_script("document.querySelector('.item').matches('span.item')")
            .unwrap(),
        "true"
    );
    assert_eq!(
        doc.eval_script("document.querySelector('.item').parentElement.id")
            .unwrap(),
        "\"root\""
    );
    assert_eq!(
        doc.eval_script("document.querySelector('#root').children.length")
            .unwrap(),
        "3"
    );

    // createElement + appendChild + textContent + setAttribute
    doc.eval_script(
        "const root = document.querySelector('#root');
         const n = document.createElement('b');
         n.textContent = 'new';
         n.setAttribute('data-k', 'v');
         root.appendChild(n);",
    )
    .unwrap();
    doc.pump(&mut m());
    let root = doc.query("#root").unwrap();
    assert_eq!(doc.dom().child_elements(root).count(), 4);

    // classList mutation + state + innerHTML round trip
    doc.eval_script("document.querySelector('#root').classList.add('c')")
        .unwrap();
    assert!(
        doc.dom()
            .node(root)
            .as_element()
            .unwrap()
            .classes
            .iter()
            .any(|c| c == "c")
    );
    doc.eval_script("document.querySelector('#root').innerHTML = '<i id=only>x</i>'")
        .unwrap();
    doc.pump(&mut m());
    assert!(doc.query("#only").is_some());
    assert_eq!(doc.dom().child_elements(root).count(), 1);
}

#[cfg(feature = "script")]
#[test]
fn inner_and_outer_html_getters_serialize_real_markup() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=w></div>");
    doc.pump(&mut m());
    // set some non-trivial markup, then read it back
    doc.eval_script(
        "document.querySelector('#w').innerHTML = '<p class=t>a &amp; <b>b</b></p><img src=x>'",
    )
    .unwrap();
    assert_eq!(
        doc.eval_script("document.querySelector('#w').innerHTML")
            .unwrap(),
        "\"<p class=\\\"t\\\">a &amp; <b>b</b></p><img src=\\\"x\\\">\""
    );
    assert_eq!(
        doc.eval_script("document.querySelector('#w').outerHTML")
            .unwrap(),
        "\"<div id=\\\"w\\\"><p class=\\\"t\\\">a &amp; <b>b</b></p><img src=\\\"x\\\"></div>\""
    );
    // it is NOT text_content (the old stand-in would have been "a & b")
    assert_ne!(
        doc.eval_script("document.querySelector('#w').innerHTML")
            .unwrap(),
        doc.eval_script("document.querySelector('#w').textContent")
            .unwrap()
    );
}

#[cfg(feature = "script")]
#[test]
fn hyperlink_navigate_reaches_a_js_window_listener() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<a id=lnk href='https://example.com/x'>go</a>");
    doc.pump(&mut m());

    doc.eval_script(
        "globalThis.hit = null;
         window.addEventListener('navigate', e => {
             globalThis.hit = e.target.getAttribute('href');
             e.preventDefault();
         });",
    )
    .unwrap();

    let lnk = doc.query("#lnk").unwrap();
    doc.dispatch_dom_event(lnk, EventKind::Click);
    assert_eq!(
        doc.eval_script("globalThis.hit").unwrap(),
        "\"https://example.com/x\""
    );
}

/// `invoke` routes to the attached behavior, which can mutate through its
/// ctx; a method nobody answers, or an element without behaviors, throws a
/// `TypeError` (ADR-0132).
#[cfg(feature = "script")]
#[test]
fn invoke_routes_to_the_attached_behavior() {
    use crate::behavior::{Behavior, BehaviorCtx};
    use rwg_value::Value;

    struct Adder;
    impl Behavior for Adder {
        fn invoke(
            &mut self,
            node: NodeId,
            method: &str,
            args: &[Value],
            ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Result<Value, String>> {
            match method {
                "sum" => Some(Ok(Value::Float(
                    args.iter().filter_map(Value::as_f64).sum(),
                ))),
                "touch" => {
                    ctx.set_attribute(node, "touched", "1");
                    Some(Ok(Value::Bool(true)))
                }
                _ => None,
            }
        }
    }
    let thrown = |doc: &mut Document, src: &str| {
        doc.eval_script(&format!(
            "(() => {{ try {{ {src}; return 'no throw'; }} catch (e) {{ return e.name; }} }})()"
        ))
        .unwrap()
    };

    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.register_behavior("adder", |_| Adder);
    doc.load_html("<style>#a{behavior:adder}</style><div id=a></div>");
    doc.pump(&mut m());
    let a = doc.query("#a").unwrap();

    assert_eq!(
        doc.eval_script("document.querySelector('#a').invoke('sum', 1, 2, 3.5)")
            .unwrap(),
        "6.5"
    );
    assert_eq!(
        thrown(&mut doc, "document.querySelector('#a').invoke('nope')"),
        "\"TypeError\""
    );
    // invoke can mutate through the ctx
    doc.eval_script("document.querySelector('#a').invoke('touch')")
        .unwrap();
    assert_eq!(doc.dom().get_attribute(a, "touched"), Some("1"));

    // an element with no behavior: a TypeError, no panic
    doc.eval_script("document.body.appendChild(document.createElement('i'))")
        .unwrap();
    assert_eq!(
        thrown(&mut doc, "document.querySelector('i').invoke('sum', 9)"),
        "\"TypeError\""
    );
}

/// ADR-0132: `invoke` and declared direct methods reach the same native
/// handler; the first behavior that answers wins; the DOM API keeps its
/// names; methods follow behaviors attaching to and detaching from a live
/// wrapper.
#[cfg(feature = "script")]
#[test]
fn invoke_and_direct_methods_follow_the_attached_behaviors() {
    use crate::behavior::{Behavior, BehaviorCtx};
    use rwg_value::Value;

    struct Svc;
    impl Behavior for Svc {
        fn script_methods(&self) -> &'static [&'static str] {
            &["echo", "fail", "on"]
        }
        fn invoke(
            &mut self,
            _node: NodeId,
            method: &str,
            args: &[Value],
            _ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Result<Value, String>> {
            Some(match (method, args) {
                ("echo", [Value::String(s)]) => Ok(Value::string(s.trim())),
                ("echo", _) => Err("echo expects one string".into()),
                ("fail", _) => Err("native failure".into()),
                _ => return None,
            })
        }
    }
    struct Other;
    impl Behavior for Other {
        fn script_methods(&self) -> &'static [&'static str] {
            &["echo", "extra"]
        }
        fn invoke(
            &mut self,
            _node: NodeId,
            method: &str,
            _args: &[Value],
            _ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Result<Value, String>> {
            match method {
                "echo" => Some(Ok(Value::string("other"))),
                "extra" => Some(Ok(Value::Int(1))),
                _ => None,
            }
        }
    }

    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.register_behavior("svc", |_| Svc);
    doc.register_behavior("other", |_| Other);
    doc.load_html(
        "<style>.both{behavior:svc other} .other{behavior:other}</style>\
         <div id=a class=both></div><div id=b></div>",
    );
    doc.pump(&mut m());
    let js = |doc: &mut Document, src: &str| doc.eval_script(src).unwrap();
    js(&mut doc, "globalThis.a = document.querySelector('#a')");

    // direct and explicit calls: the first behavior in attach order answers
    assert_eq!(js(&mut doc, "a.echo(' hi ')"), "\"hi\"");
    assert_eq!(js(&mut doc, "a.invoke('echo', ' hi ')"), "\"hi\"");
    assert_eq!(js(&mut doc, "a.extra()"), "1");
    // a native error throws, with the message
    assert_eq!(
        js(
            &mut doc,
            "(() => { try { a.echo(5) } catch (e) { return e.message } })()"
        ),
        "\"echo expects one string\""
    );
    // `on` is the DOM API's; the native one is reachable through `invoke`
    assert_eq!(js(&mut doc, "a.on === Element.prototype.on"), "true");
    assert_eq!(
        js(
            &mut doc,
            "(() => { try { a.invoke('on') } catch (e) { return e.name } })()"
        ),
        "\"TypeError\""
    );

    // a behavior attaching to an element whose wrapper already exists
    js(&mut doc, "globalThis.b = document.querySelector('#b')");
    assert_eq!(js(&mut doc, "typeof b.extra"), "\"undefined\"");
    js(&mut doc, "b.className = 'other'");
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "b.extra()"), "1");

    // `svc` detaches from #a: `echo` now reaches `other`, `fail` is gone
    js(&mut doc, "a.className = 'other'");
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "a.echo('x')"), "\"other\"");
    assert_eq!(js(&mut doc, "'fail' in a"), "false");

    // every behavior detaches: no methods left
    js(&mut doc, "a.className = ''");
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "'echo' in a || 'extra' in a"), "false");

    // the element leaves the tree: its live wrapper loses them too
    js(&mut doc, "b.remove()");
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "'extra' in b"), "false");
}

#[cfg(feature = "script")]
#[test]
fn script_capture_listeners_fire_first_and_remove_by_identity() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=outer><button id=inner>x</button></div>");
    doc.pump(&mut m());
    let inner = doc.query("#inner").unwrap();

    doc.eval_script(
        "globalThis.log = [];
         (() => {
           const o = document.querySelector('#outer'), i = document.querySelector('#inner');
           o.addEventListener('click', () => log.push('o-capture'), { capture: true });
           o.addEventListener('click', () => log.push('o-bubble'));
           i.addEventListener('click', () => log.push('i'));
         })();",
    )
    .unwrap();
    doc.dispatch_dom_event(inner, EventKind::Click);
    // capture (root->target) then target then bubble (target->root)
    assert_eq!(
        doc.eval_script("log.join(',')").unwrap(),
        "\"o-capture,i,o-bubble\""
    );

    // removeEventListener(type, fn) by callback identity
    doc.eval_script(
        "log.length = 0;
         (() => {
           const i = document.querySelector('#inner');
           const h = () => log.push('h');
           i.addEventListener('click', h);
           i.removeEventListener('click', h);
         })();",
    )
    .unwrap();
    doc.dispatch_dom_event(inner, EventKind::Click);
    // `h` was removed by identity -> it never runs; the listeners from the
    // first block are untouched
    assert_eq!(
        doc.eval_script("log.join(',')").unwrap(),
        "\"o-capture,i,o-bubble\""
    );

    // a capture listener can stopPropagation before the target sees it
    doc.eval_script(
        "log.length = 0;
         (() => {
           const o = document.querySelector('#outer');
           o.addEventListener('keydown', (e) => { log.push('stop'); e.stopPropagation(); }, true);
           document.querySelector('#inner').addEventListener('keydown', () => log.push('i-kd'));
         })();",
    )
    .unwrap();
    doc.dispatch_dom_event(inner, EventKind::KeyDown);
    assert_eq!(doc.eval_script("log.join(',')").unwrap(), "\"stop\"");
}

#[cfg(feature = "script")]
#[test]
fn window_key_matches_between_dom_and_script() {
    assert_eq!(rwg_dom::WINDOW_KEY, rwg_script::WINDOW_KEY);
}

#[cfg(feature = "script")]
#[test]
fn js_window_listener_catches_a_bubbled_event_from_an_element() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<div id=box><a id=lnk href='#'>go</a></div>");
    doc.pump(&mut m());
    let lnk = doc.query("#lnk").unwrap();

    doc.eval_script(
        "globalThis.log = [];
         window.addEventListener('navigate', e => {
             log.push(e.type + '/' + e.target.id + '/' + (e.currentTarget === window));
         });
         document.querySelector('#box').addEventListener('navigate', () => log.push('box'));",
    )
    .unwrap();

    // a plain bubbling event from the <a> reaches #box then the window
    doc.dispatch_dom_event(lnk, EventKind::Navigate);
    assert_eq!(
        doc.eval_script("log.join(',')").unwrap(),
        "\"box,navigate/lnk/true\""
    );

    // stopPropagation on the element keeps the window from seeing it
    doc.eval_script(
        "log.length = 0;
         document.querySelector('#box').addEventListener('navigate', e => e.stopPropagation());",
    )
    .unwrap();
    doc.dispatch_dom_event(lnk, EventKind::Navigate);
    assert_eq!(doc.eval_script("log.join(',')").unwrap(), "\"box\"");
}

// --- script timers (ADR-0099) -------------------------------------------------

#[cfg(feature = "script")]
fn timer_doc(script: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.set_animation_time(0.0);
    doc.load_html(&format!("<div id=log></div><script>{script}</script>"));
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

#[cfg(feature = "script")]
fn log_of(doc: &Document) -> String {
    doc.dom().text_content(doc.query("#log").unwrap())
}

/// `setTimeout` fires once its delay has passed on the animation clock;
/// `clearTimeout` stops one; the host learns when to wake.
#[cfg(feature = "script")]
#[test]
fn set_timeout_runs_on_the_animation_clock() {
    let mut doc = timer_doc(
        "const log = s => document.querySelector('#log').textContent += s + ';';
         setTimeout(() => log('a'), 100);
         const b = setTimeout(() => log('b'), 50);
         setTimeout((x, y) => log(x + y), 200, 'c', 'd');
         clearTimeout(b);",
    );
    assert_eq!(doc.next_timer_in(), Some(100.0));
    frame(&mut doc, 99.0);
    assert_eq!(log_of(&doc), "");
    frame(&mut doc, 100.0);
    assert_eq!(log_of(&doc), "a;");
    frame(&mut doc, 300.0);
    assert_eq!(log_of(&doc), "a;cd;");
    assert_eq!(doc.next_timer_in(), None);
}

/// `setInterval` re-arms (a missed beat isn't replayed); `clearInterval`
/// from its own callback stops it.
#[cfg(feature = "script")]
#[test]
fn set_interval_repeats_until_cleared() {
    let mut doc = timer_doc(
        "let n = 0;
         const id = setInterval(() => {
           n++;
           document.querySelector('#log').textContent = String(n);
           if (n === 3) clearInterval(id);
         }, 10);",
    );
    frame(&mut doc, 10.0);
    frame(&mut doc, 20.0);
    assert_eq!(log_of(&doc), "2");
    frame(&mut doc, 75.0); // several beats missed: one call
    assert_eq!(log_of(&doc), "3");
    frame(&mut doc, 200.0);
    assert_eq!(log_of(&doc), "3", "cleared");
    assert_eq!(doc.next_timer_in(), None);
}

/// `requestAnimationFrame` runs at the next frame with its time, before
/// the frame's restyle; one queued from a callback waits for the frame
/// after; the document reports it's animating while one waits.
#[cfg(feature = "script")]
#[test]
fn request_animation_frame_drives_a_script_animation() {
    let mut doc = timer_doc(
        "let frames = 0;
         function step(t) {
           frames++;
           document.querySelector('#log').textContent = frames + '@' + t;
           if (frames < 3) requestAnimationFrame(step);
         }
         requestAnimationFrame(step);",
    );
    // the load's own pump was the first frame
    assert_eq!(log_of(&doc), "1@0");
    assert!(doc.animating(), "the next one is queued");
    frame(&mut doc, 16.0);
    assert_eq!(log_of(&doc), "2@16");
    frame(&mut doc, 32.0);
    assert_eq!(log_of(&doc), "3@32");
    assert!(!doc.animating());
    frame(&mut doc, 48.0);
    assert_eq!(log_of(&doc), "3@32");
}

/// The script `document` is the document node (ADR-0161):
/// `documentElement` is `<html>`, whose `parentNode` is `document`; a
/// search covers the whole document; a listener on `document` runs between
/// the window and `<html>` with `currentTarget === document`; events carry
/// `eventPhase`.
#[cfg(feature = "script")]
#[test]
fn the_script_document_is_the_document_node() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<style>#x{width:100px;height:100px}</style><div id=x></div>         <script>           globalThis.log = [];           const html = document.documentElement;           const x = document.querySelector('#x');           window.addEventListener('click', () => log.push('win'));           window.addEventListener('click', () => log.push('win-cap'), true);           document.addEventListener('click', e => log.push('doc ' + e.eventPhase + ' ' + (e.currentTarget === document)));           document.addEventListener('click', e => log.push('doc-cap ' + e.eventPhase), true);           html.addEventListener('click', e => log.push('html ' + e.eventPhase));           x.addEventListener('click', e => log.push('x ' + e.eventPhase));           const gone = () => log.push('removed');           document.addEventListener('click', gone);           document.removeEventListener('click', gone);         </script>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    assert_eq!(
        eval(&mut doc, "document.documentElement.tagName"),
        "\"html\""
    );
    assert_eq!(
        eval(&mut doc, "document.getElementById('x').tagName"),
        "\"div\""
    );
    assert_eq!(eval(&mut doc, "document.getElementById('nope')"), "null");
    assert_eq!(
        eval(&mut doc, "document.documentElement.parentNode === document"),
        "true"
    );
    assert_eq!(
        eval(&mut doc, "document.documentElement.parentElement"),
        "null"
    );
    assert_eq!(
        eval(&mut doc, "document.body.parentElement.tagName"),
        "\"html\""
    );
    assert_eq!(
        eval(&mut doc, "!!document.querySelector('html') && !!$('style')"),
        "true"
    );
    assert_eq!(eval(&mut doc, "$$('*')[0].tagName"), "\"html\"");
    let at = Point::new(10.0, 10.0);
    doc.pointer_moved(at, Modifiers::default(), 0);
    doc.pointer_down(at, MouseButton::Left, Modifiers::default());
    doc.pointer_up(at, MouseButton::Left, Modifiers::default());
    doc.pump(&mut m());
    assert_eq!(
        eval(&mut doc, "log.join(', ')"),
        "\"win-cap, doc-cap 1, x 2, html 3, doc 3 true, win\""
    );
}

#[cfg(feature = "script")]
fn assert_script_client_rect(doc: &mut Document, selector: &str) {
    let native = doc
        .viewport_rect_of(doc.query(selector).unwrap())
        .unwrap_or_default();
    let script = doc
        .eval_script(&format!(
            "(() => {{ const r = document.querySelector('{selector}').getBoundingClientRect(); \
             return [r.x,r.y,r.width,r.height,r.left,r.top,r.right,r.bottom]; }})()"
        ))
        .unwrap();
    assert_eq!(
        script,
        format!(
            "[{},{},{},{},{},{},{},{}]",
            native.x,
            native.y,
            native.w,
            native.h,
            native.x,
            native.y,
            native.right(),
            native.bottom()
        ),
        "JS and native viewport geometry disagree for {selector}"
    );
}

/// JS sees the sticky box and its descendants where they are painted, not at
/// their scrolled layout positions (ADR-0163, ADR-0174).
#[cfg(feature = "script")]
#[test]
fn script_client_rect_tracks_sticky_scroller_descendants() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #sc{margin:20px;width:180px;height:120px;\
         padding:7px;border:3px solid;overflow:scroll;scrollbar-width:8px;scrollbar-margin:0}\
         #h{position:sticky;top:5px;left:6px;width:110px;height:50px}\
         #overlay{position:absolute;top:0;left:0;width:100%;height:100%}\
         #label{margin:4px;width:30px;height:12px} #rows{width:900px;height:1600px}\
         #hidden{display:none}</style><div id=sc><div id=h><div id=overlay>\
         <div id=label>Drop</div></div></div><div id=rows></div><div id=hidden></div></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let sc = doc.query("#sc").unwrap();
    let h = doc.query("#h").unwrap();
    let port = {
        let d = doc.inner.borrow();
        let b = d.layout.get(sc).unwrap();
        b.border_box.deflate(b.border).deflate(b.scrollbar)
    };
    for (x, y) in [
        (0.0, 0.0),
        (50.0, 80.0),
        (400.0, 950.0),
        (1.0e6, 1.0e6),
        (0.0, 0.0),
    ] {
        doc.scroll_to(sc, x, y, false);
        doc.pump(&mut mm);
        if x > 0.0 {
            let at = doc.viewport_rect_of(h).unwrap();
            assert_eq!(at.x, port.x + 6.0);
            assert_eq!(at.y, port.y + 5.0);
        }
        for selector in ["#sc", "#h", "#overlay", "#label", "#rows", "#hidden"] {
            assert_script_client_rect(&mut doc, selector);
        }
        assert_eq!(
            doc.eval_script("[$('#h').offsetWidth,$('#h').offsetHeight]")
                .unwrap(),
            "[110,50]"
        );
    }
}

/// A page sticky and its overlay stick, leave with their section, and return
/// to their original viewport geometry after scrolling back to zero.
#[cfg(feature = "script")]
#[test]
fn script_client_rect_tracks_page_sticky_and_section_end() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 260.0));
    doc.load_html(
        "<style>body{margin:0} #wrap{height:900px} #h{position:sticky;top:9px;height:40px}\
         #overlay{position:absolute;top:0;left:0;width:100%;height:100%}\
         #label{margin:4px;width:30px;height:12px} #rows{height:860px}\
         #after{height:900px}</style><div id=wrap><div id=h><div id=overlay>\
         <div id=label>Drop</div></div></div><div id=rows></div></div><div id=after></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let h = doc.query("#h").unwrap();
    for y in [0.0, 500.0, 1000.0, 1.0e6, 0.0] {
        doc.scroll_to(doc.document(), 0.0, y, false);
        doc.pump(&mut mm);
        let at = doc.viewport_rect_of(h).unwrap();
        if y <= 500.0 {
            assert_eq!(at.y, 9.0);
        } else {
            assert!(at.bottom() < 0.0, "the section end pushes the heading out");
        }
        for selector in ["#h", "#overlay", "#label", "#rows", "#after"] {
            assert_script_client_rect(&mut doc, selector);
        }
    }
}

#[cfg(feature = "script")]
#[test]
fn script_dom_metrics_and_relations() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400., 300.));
    doc.load_html(
        r#"<style>body{margin:0} #port{position:relative; margin:10px; padding:6px;
        border:3px solid red; width:160px;height:80px;overflow:auto;scrollbar-width:10px;
        scrollbar-margin:0} #large{width:300px;height:200px} #tall{height:800px}
        #pin{position:fixed;top:3px;left:8px} #abs{position:absolute;left:20px;top:25px}
        </style><div id=port> <div id=large></div> text <button id=abs>x</button> </div>
        <div id=tall></div><div id=pin></div><div hidden id=gone></div>"#,
    );
    doc.pump(&mut m());
    let mut eval = |s: &str| doc.eval_script(s).unwrap();
    eval("const p=$('#port'), a=$('#abs'), t=$('#large'), root=document.documentElement");
    assert_eq!(
        eval("[innerWidth,innerHeight,root.clientWidth<innerWidth,root.scrollHeight>innerHeight]"),
        "[400,300,true,true]"
    );
    assert_eq!(
        eval(
            "[p.clientLeft,p.clientTop,p.clientWidth<172,p.clientHeight<92,p.offsetWidth,p.offsetHeight]"
        ),
        "[3,3,true,true,178,98]"
    );
    assert_eq!(
        eval("[p.scrollWidth,p.scrollHeight>200,p.scrollWidth>p.clientWidth]"),
        "[312,true,true]"
    );
    assert_eq!(
        eval(
            "[a.offsetParent===p,a.offsetLeft,a.offsetTop,$('#pin').offsetParent,$('#gone').clientWidth]"
        ),
        "[true,20,25,null,0]"
    );
    assert_eq!(
        eval(
            "[p.childElementCount,p.lastElementChild===a,a.previousElementSibling===t,t.nextElementSibling===a,a.nextElementSibling]"
        ),
        "[2,true,true,true,null]"
    );
    assert_eq!(
        eval("[document.elementFromPoint(22,22)===t,document.elementFromPoint(400,0)]"),
        "[true,null]"
    );
    assert_eq!(
        eval(
            "p.scrollTo(999,999); window.scrollTo(0,40); [p.scrollLeft===p.scrollWidth-p.clientWidth,p.scrollTop===p.scrollHeight-p.clientHeight,scrollX,scrollY,a.offsetLeft]"
        ),
        "[true,true,0,40,20]"
    );
    eval("p.style.scrollbarGutter='overlay'");
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("[p.clientWidth,p.clientHeight]").unwrap(),
        "[172,92]"
    );
}

#[cfg(feature = "script")]
#[test]
fn script_dom_reflected_properties() {
    let mut doc = Document::new();
    doc.load_html("<input id=x><div id=y></div>");
    doc.pump(&mut m());
    let mut eval = |s: &str| doc.eval_script(s).unwrap();
    eval("const x=$('#x'), y=$('#y'), z=document.createElement('span')");
    assert_eq!(
        eval("[x.tabIndex,y.tabIndex,x.isConnected,z.isConnected]"),
        "[0,-1,true,false]"
    );
    eval(
        "x.name='n'; x.title='tip'; x.placeholder='type'; x.readOnly=true; x.disabled=true; y.hidden=true; y.tabIndex=-3; y.append(z)",
    );
    assert_eq!(
        eval(
            "[x.getAttribute('name'),x.title,x.placeholder,x.hasAttribute('readonly'),x.disabled,y.hidden,y.tabIndex,z.isConnected]"
        ),
        r#"["n","tip","type",true,true,true,-3,true]"#
    );
    assert_eq!(
        eval(
            "[x.toggleAttribute('title',true),x.title,x.toggleAttribute('title'),x.title,x.getAttributeNames().includes('readonly')]"
        ),
        r#"[true,"tip",false,"",true]"#
    );
    assert_eq!(
        eval(
            "x.disabled=false; z.remove(); [x.hasAttribute('disabled'),z.isConnected,z.previousElementSibling]"
        ),
        "[false,false,null]"
    );
}

/// The DOM API fill-in (ADR-0163): `getBoundingClientRect` / `offsetWidth`,
/// `getComputedStyle`, `dataset`, `queueMicrotask`, passive listeners.
#[cfg(feature = "script")]
#[test]
fn script_dom_api_rects_computed_style_dataset_microtasks_passive() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #x{margin:10px 0 0 20%;width:100px;height:50px;color:red;\
         opacity:.5;padding:2px;--gap: 8px ;font-size:2em} #s{height:40px;overflow:auto}\
         #s div{height:30px}</style>\
         <div id=x data-user-id=7></div>\
         <div id=s><div></div><div></div><div id=deep></div></div>\
         <input type=checkbox id=cb>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    // rects: viewport px, after scrolling too
    assert_eq!(
        eval(&mut doc, "JSON.stringify($('#x').getBoundingClientRect())"),
        "\"{\\\"x\\\":80,\\\"y\\\":10,\\\"width\\\":104,\\\"height\\\":54,\\\"left\\\":80,\\\"top\\\":10,\\\"right\\\":184,\\\"bottom\\\":64}\""
    );
    assert_eq!(eval(&mut doc, "$('#x').offsetWidth"), "104");
    let deep_y = |doc: &mut Document| {
        doc.eval_script("$('#deep').getBoundingClientRect().top")
            .unwrap()
    };
    let before: f64 = deep_y(&mut doc).parse().unwrap();
    eval(&mut doc, "$('#s').scrollTop = 25");
    doc.pump(&mut m());
    let after: f64 = deep_y(&mut doc).parse().unwrap();
    assert_eq!(before - after, 25.0);
    // computed style: used px, typed values, keywords, custom properties
    let cs = |doc: &mut Document, js: &str| {
        doc.eval_script(&format!("getComputedStyle($('#x')){js}"))
            .unwrap()
    };
    assert_eq!(cs(&mut doc, ".width"), "\"100px\"");
    assert_eq!(cs(&mut doc, ".getPropertyValue('margin-left')"), "\"80px\"");
    assert_eq!(cs(&mut doc, ".color"), "\"rgb(255, 0, 0)\"");
    assert_eq!(cs(&mut doc, ".backgroundColor"), "\"rgba(0, 0, 0, 0)\"");
    assert_eq!(cs(&mut doc, ".opacity"), "\"0.5\"");
    assert_eq!(cs(&mut doc, ".fontSize"), "\"32px\"");
    assert_eq!(cs(&mut doc, ".display"), "\"block\"");
    assert_eq!(cs(&mut doc, ".flexWrap"), "\"nowrap\"");
    assert_eq!(cs(&mut doc, ".zIndex"), "\"auto\"");
    assert_eq!(cs(&mut doc, ".transform"), "\"none\"");
    assert_eq!(cs(&mut doc, ".getPropertyValue('--gap')"), "\"8px\"");
    assert_eq!(cs(&mut doc, ".getPropertyValue('no-such-thing')"), "\"\"");
    // dataset
    assert_eq!(eval(&mut doc, "$('#x').dataset.userId"), "\"7\"");
    eval(&mut doc, "$('#x').dataset.fooBar = 'yes'");
    assert_eq!(
        eval(&mut doc, "$('#x').getAttribute('data-foo-bar')"),
        "\"yes\""
    );
    assert_eq!(
        eval(&mut doc, "Object.keys($('#x').dataset).join()"),
        "\"userId,fooBar\""
    );
    eval(&mut doc, "delete $('#x').dataset.userId");
    assert_eq!(eval(&mut doc, "'userId' in $('#x').dataset"), "false");
    // microtasks run after the current script, before the pump ends
    eval(
        &mut doc,
        "globalThis.log = []; queueMicrotask(() => log.push('micro')); log.push('sync')",
    );
    doc.pump(&mut m());
    assert_eq!(eval(&mut doc, "log.join()"), "\"sync,micro\"");
    // a passive listener's preventDefault doesn't cancel the click
    let cb = doc.query("#cb").unwrap();
    eval(
        &mut doc,
        "$('#cb').addEventListener('click', e => e.preventDefault(), { passive: true })",
    );
    let b = doc.box_of(cb).unwrap();
    let at = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_moved(at, Modifiers::default(), 0);
    doc.pointer_down(at, MouseButton::Left, Modifiers::default());
    doc.pointer_up(at, MouseButton::Left, Modifiers::default());
    doc.pump(&mut m());
    assert!(
        doc.dom().has_state(cb, StateKind::Checked),
        "passive: not cancelled"
    );
    eval(
        &mut doc,
        "$('#cb').addEventListener('click', e => e.preventDefault())",
    );
    doc.pointer_down(at, MouseButton::Left, Modifiers::default());
    doc.pointer_up(at, MouseButton::Left, Modifiers::default());
    doc.pump(&mut m());
    assert!(
        doc.dom().has_state(cb, StateKind::Checked),
        "cancelled: stays checked"
    );
}

/// Fallible calls say why (ADR-0164): a selector that doesn't parse, a
/// freed node, a node of the wrong kind. The plain calls still ignore it.
#[test]
fn try_calls_report_bad_selectors_freed_and_wrong_nodes() {
    let mut doc = Document::new();
    doc.load_html("<div id=x>text</div><p id=gone></p>");
    let x = doc.query("#x").unwrap();
    assert_eq!(doc.try_query("#x"), Ok(Some(x)));
    assert_eq!(doc.try_query("#nope"), Ok(None));
    match doc.try_query("div[") {
        Err(DocumentError::Selector(e)) => {
            assert_eq!(e.selector, "div[");
            assert!(e.to_string().contains("not a valid selector"), "{e}");
        }
        other => panic!("{other:?}"),
    }
    assert!(doc.try_query_all("::").is_err());
    assert_eq!(doc.query("div["), None);
    assert!(doc.query_all("div[").is_empty());

    let text = doc.dom().children(x).next().unwrap();
    assert_eq!(
        doc.try_set_attribute(text, "a", "b"),
        Err(DocumentError::NotAnElement(text))
    );
    assert_eq!(doc.try_set_text(text, "new"), Ok(()));
    assert_eq!(doc.dom().text_content(x), "new");
    let gone = doc.query("#gone").unwrap();
    doc.set_inner_html(doc.query("body").unwrap(), "<div id=x2></div>");
    assert_eq!(
        doc.try_set_attribute(gone, "a", "b"),
        Err(DocumentError::NoSuchNode(gone))
    );
    assert_eq!(
        doc.try_remove_attribute(gone, "a"),
        Err(DocumentError::NoSuchNode(gone))
    );
    assert_eq!(
        doc.try_set_inner_html(gone, "<b></b>"),
        Err(DocumentError::NoSuchNode(gone))
    );
    assert_eq!(
        doc.try_set_text(gone, "x"),
        Err(DocumentError::NoSuchNode(gone))
    );
    let x2 = doc.query("#x2").unwrap();
    assert_eq!(doc.try_set_attribute(x2, "title", "t"), Ok(()));
    assert_eq!(doc.dom().get_attribute(x2, "title"), Some("t"));
    // the plain calls: ignored, no panic
    doc.set_attribute(gone, "a", "b");
    doc.set_inner_html(gone, "<b></b>");
}

/// A search with a selector that doesn't parse throws a `SyntaxError`, as
/// in browsers; a valid selector that matches nothing doesn't (ADR-0164).
#[cfg(feature = "script")]
#[test]
fn script_searches_throw_on_a_bad_selector() {
    let mut doc = Document::new();
    doc.load_html("<div id=x><b></b></div>");
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    let threw = |doc: &mut Document, call: &str| {
        doc.eval_script(&format!(
            "(() => {{ try {{ {call}; return 'no'; }} catch (e) {{ return e instanceof SyntaxError ? 'syntax' : String(e); }} }})()"
        ))
        .unwrap()
    };
    for call in [
        "document.querySelector('div[')",
        "document.querySelectorAll('::')",
        "$('#x').querySelector('b[')",
        "$('#x').closest('))')",
        "$('#x').matches('[[')",
    ] {
        assert_eq!(threw(&mut doc, call), "\"syntax\"", "{call}");
    }
    assert_eq!(eval(&mut doc, "document.querySelector('#nope')"), "null");
    assert_eq!(eval(&mut doc, "$('#x').matches('span')"), "false");
    assert_eq!(eval(&mut doc, "$('#x').closest('section')"), "null");
    assert_eq!(eval(&mut doc, "$('#x').matches('div')"), "true");
}

/// `KeyboardEvent.location` from the physical code (ADR-0165).
#[test]
fn key_location_comes_from_the_code() {
    assert_eq!(Code::ShiftLeft.location(), Location::Left);
    assert_eq!(Code::ControlRight.location(), Location::Right);
    assert_eq!(Code::AltRight.location(), Location::Right);
    assert_eq!(Code::MetaLeft.location(), Location::Left);
    assert_eq!(Code::Numpad7.location(), Location::Numpad);
    assert_eq!(Code::NumpadEnter.location(), Location::Numpad);
    assert_eq!(
        Code::ArrowLeft.location(),
        Location::Standard,
        "an arrow isn't a sided modifier"
    );
    assert_eq!(Code::KeyA.location(), Location::Standard);
    assert_eq!(Code::Unidentified.location(), Location::Standard);
}

/// A script key event has `location` and `getModifierState`, AltGr included
/// (ADR-0165).
#[cfg(feature = "script")]
#[test]
fn script_key_events_carry_location_and_modifier_state() {
    let mut doc = Document::new();
    doc.load_html(
        "<input id=f><script>globalThis.log = [];\
         $('#f').addEventListener('keydown', e => log.push([e.key, e.location,\
           e.getModifierState('AltGraph'), e.getModifierState('Control'),\
           e.getModifierState('Shift'), e.getModifierState('CapsLock')].join(' ')));\
         </script>",
    );
    doc.pump(&mut m());
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), true);
    doc.key_down(
        NamedKey::Shift,
        Code::ShiftRight,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        false,
    );
    doc.key_down('7', Code::Numpad7, Modifiers::default(), false);
    let altgr = Modifiers {
        ctrl: true,
        alt: true,
        alt_graph: true,
        ..Default::default()
    };
    doc.key_down('@', Code::KeyQ, altgr, false);
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("log.join('|')").unwrap(),
        "\"Shift 2 false false true false|7 3 false false false false|@ 0 true true false false\""
    );
    // AltGr still types
    assert_eq!(doc.eval_script("$('#f').value").unwrap(), "\"7@\"");
}

/// A behavior's script properties (ADR-0166): read-only and writable ones,
/// a refused value throwing, an `Element` API member shadowed, a script
/// component's own member winning, the same values from Rust, and the
/// properties leaving with the behavior.
#[cfg(feature = "script")]
#[test]
fn behavior_properties_read_write_shadow_and_follow_the_behavior() {
    use crate::behavior::{Behavior, BehaviorCtx, ScriptProperty};
    use rwg_value::Value;

    struct Counter {
        count: i32,
        label: String,
    }
    impl Behavior for Counter {
        fn script_properties(&self) -> &'static [ScriptProperty] {
            const P: &[ScriptProperty] = &[
                ScriptProperty::read_only("count"),
                ScriptProperty::read_write("label"),
                ScriptProperty::read_write("value"),
            ];
            P
        }
        fn get_property(
            &mut self,
            _node: NodeId,
            name: &str,
            _ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Value> {
            match name {
                "count" => Some(Value::Int(self.count)),
                "label" => Some(Value::string(&self.label)),
                "value" => Some(Value::Int(self.count * 10)),
                _ => None,
            }
        }
        fn set_property(
            &mut self,
            _node: NodeId,
            name: &str,
            value: &Value,
            _ctx: &mut BehaviorCtx<'_>,
        ) -> Option<Result<(), String>> {
            match name {
                "label" => {
                    let s = value.to_string();
                    if s.is_empty() {
                        return Some(Err("a label can't be empty".into()));
                    }
                    self.label = s;
                    self.count += 1;
                    Some(Ok(()))
                }
                "value" => {
                    self.count = value.as_f64().unwrap_or(0.0) as i32;
                    Some(Ok(()))
                }
                _ => None,
            }
        }
    }

    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.register_behavior("counter", |_| Counter {
        count: 0,
        label: "start".into(),
    });
    doc.load_html(
        "<style>.c{behavior:counter}</style>\
         <div id=a class=c></div><x-own id=o class=c></x-own>\
         <script>class XOwn extends Element { get label() { return 'own'; } }</script>",
    );
    doc.pump(&mut m());
    let js = |doc: &mut Document, src: &str| doc.eval_script(src).unwrap();
    js(&mut doc, "globalThis.a = $('#a')");
    assert_eq!(js(&mut doc, "a.count"), "0");
    assert_eq!(js(&mut doc, "a.label"), "\"start\"");
    js(&mut doc, "a.label = 'go'");
    assert_eq!(js(&mut doc, "a.label + ' ' + a.count"), "\"go 1\"");
    // read-only: a plain assignment does nothing
    js(&mut doc, "a.count = 99");
    assert_eq!(js(&mut doc, "a.count"), "1");
    // a refused value throws with the behavior's message
    assert_eq!(
        js(
            &mut doc,
            "(() => { try { a.label = '' } catch (e) { return e.message } })()"
        ),
        "\"a label can't be empty\""
    );
    // shadows the Element API's `value`
    js(&mut doc, "a.value = 4");
    assert_eq!(js(&mut doc, "a.value"), "40");
    // a script component's own member wins; the rest still come through
    assert_eq!(js(&mut doc, "$('#o').label"), "\"own\"");
    assert_eq!(js(&mut doc, "$('#o').count"), "0");
    // the same from Rust
    let a = doc.query("#a").unwrap();
    assert_eq!(doc.get_property(a, "count"), Some(Value::Int(4)));
    assert_eq!(
        doc.set_property(a, "label", &Value::string("rust")),
        Some(Ok(()))
    );
    assert_eq!(js(&mut doc, "a.label"), "\"rust\"");
    assert_eq!(doc.get_property(a, "nope"), None);
    // the behavior leaves: its properties go, the Element API's `value` is back
    js(&mut doc, "a.className = ''");
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "'count' in a"), "false");
    assert_eq!(js(&mut doc, "a.value"), "\"\"");
}

/// A `<textarea>`'s selection is assignable through its properties
/// (ADR-0166), the other end following as in browsers.
#[cfg(feature = "textarea")]
#[cfg(feature = "script")]
#[test]
fn textarea_selection_properties_are_assignable() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html("<textarea id=t>hello world</textarea>");
    doc.pump(&mut m());
    let js = |doc: &mut Document, src: &str| doc.eval_script(src).unwrap();
    js(&mut doc, "globalThis.t = $('#t'); t.selectionEnd = 5");
    assert_eq!(
        js(&mut doc, "[t.selectionStart, t.selectionEnd].join()"),
        "\"0,5\""
    );
    js(&mut doc, "t.selectionStart = 8");
    assert_eq!(
        js(&mut doc, "[t.selectionStart, t.selectionEnd].join()"),
        "\"8,8\""
    );
    js(&mut doc, "globalThis.v0 = t.version; t.value = 'abc'");
    assert_eq!(
        js(&mut doc, "t.value + ' ' + (t.version > v0)"),
        "\"abc true\""
    );
    assert_eq!(js(&mut doc, "t.selectionDirection"), "\"forward\"");
}

/// Rust functions exposed to script (ADR-0167): a global one and one inside
/// a namespace, data both ways, an error thrown, state the closure keeps,
/// replacing a function, surviving a new document, a bad path refused.
#[cfg(feature = "script")]
#[test]
fn exposed_rust_functions_are_callable_from_script() {
    use rwg_value::Value;
    let mut doc = Document::new();
    let calls = Rc::new(Cell::new(0));
    let c2 = calls.clone();
    doc.expose("app.files.count", move |_, args| {
        c2.set(c2.get() + 1);
        Ok(Value::Int(args.len() as i32))
    })
    .unwrap();
    doc.expose("sum", |_, args| {
        let mut total = 0.0;
        for a in args {
            match a.as_f64() {
                Some(n) => total += n,
                None => return Err(format!("not a number: {a}")),
            }
        }
        Ok(Value::Float(total))
    })
    .unwrap();
    doc.expose("echo", |_, args| {
        Ok(args.first().cloned().unwrap_or(Value::Undefined))
    })
    .unwrap();
    let js = |doc: &mut Document, src: &str| doc.eval_script(src).unwrap();
    assert_eq!(js(&mut doc, "app.files.count(1, 'a', null)"), "3");
    assert_eq!(js(&mut doc, "sum(1, 2, 3.5)"), "6.5");
    assert_eq!(
        js(
            &mut doc,
            "(() => { try { sum(1, 'x') } catch (e) { return e.message } })()"
        ),
        "\"not a number: x\""
    );
    // structured data round-trips
    assert_eq!(
        js(
            &mut doc,
            "JSON.stringify(echo({ a: [1, 'two', true], b: null }))"
        ),
        "\"{\\\"a\\\":[1,\\\"two\\\",true],\\\"b\\\":null}\""
    );
    assert_eq!(js(&mut doc, "echo()"), "undefined");
    assert_eq!(calls.get(), 1);
    // exposing a path again replaces its function
    doc.expose("sum", |_, _| Ok(Value::string("replaced")))
        .unwrap();
    assert_eq!(js(&mut doc, "sum(1)"), "\"replaced\"");
    // a new document keeps them
    doc.load_html("<p>new</p>");
    assert_eq!(js(&mut doc, "app.files.count(1)"), "1");
    // a path that isn't identifiers is refused
    assert!(
        doc.expose("app.bad-name", |_, _| Ok(Value::Undefined))
            .is_err()
    );
    assert!(doc.expose("", |_, _| Ok(Value::Undefined)).is_err());
}

/// Calling script functions from Rust by name (ADR-0168): a global
/// function, a method with its object as `this`, a top-level `const` and a
/// `class`'s static method, structured data both ways, a throw and a path
/// that isn't a function as errors.
#[cfg(feature = "script")]
#[test]
fn rust_calls_script_functions_by_name() {
    use rwg_value::Value;
    let mut doc = Document::new();
    doc.load_html(
        "<script>\
           function add(a, b) { return a + b; }\
           globalThis.app = { n: 3, scale(x) { return x * this.n; } };\
           const ui = { title() { return document.querySelector('p').textContent; } };\
           class Tools { static pair(o) { return [o.k, o.list.length]; } }\
           function boom() { throw new Error('nope'); }\
         </script><p>hello</p>",
    );
    assert_eq!(
        doc.call("add", &[Value::Int(2), Value::Float(0.5)])
            .unwrap(),
        Value::Float(2.5)
    );
    assert_eq!(
        doc.call("app.scale", &[Value::Int(4)]).unwrap().as_f64(),
        Some(12.0)
    );
    assert_eq!(doc.call("ui.title", &[]).unwrap(), Value::string("hello"));
    let arg = Value::Map(vec![
        (Value::string("k"), Value::string("v")),
        (
            Value::string("list"),
            Value::Array(vec![Value::Int(1), Value::Int(2)]),
        ),
    ]);
    let pair = doc.call("Tools.pair", &[arg]).unwrap();
    assert_eq!(
        pair.to_string(),
        Value::Array(vec![Value::string("v"), Value::Int(2)]).to_string()
    );
    match doc.call("boom", &[]) {
        Err(ScriptError::Exception { message }) => assert!(message.contains("nope"), "{message}"),
        other => panic!("{other:?}"),
    }
    for bad in ["nothing", "app.n", "app.nothing.deeper", "a-b", ""] {
        assert!(
            matches!(doc.call(bad, &[]), Err(ScriptError::Native(_))),
            "{bad}"
        );
    }
}

/// `el.style` (ADR-0178): the `style` attribute read and written as
/// declarations - camelCase and kebab-case names, custom properties,
/// `!important`, `cssText`, `setProperty` / `removeProperty`, `length` /
/// `item`, `;` inside brackets and quotes - and the cascade sees each write.
#[cfg(feature = "script")]
#[test]
fn script_el_style_reads_and_writes_the_style_attribute() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>#x{width:10px}</style>\
         <div id=x style=\"color: red; width: 50px !important; --k: a;b\"></div>",
    );
    doc.pump(&mut m());
    let x = doc.query("#x").unwrap();
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    let attr = |doc: &Document| doc.dom().get_attribute(x, "style").map(str::to_owned);

    assert_eq!(eval(&mut doc, "$('#x').style.color"), "\"red\"");
    assert_eq!(
        eval(&mut doc, "$('#x').style.getPropertyValue('WIDTH')"),
        "\"50px\""
    );
    assert_eq!(
        eval(&mut doc, "$('#x').style.getPropertyPriority('width')"),
        "\"important\""
    );
    // `;` splits only outside brackets / quotes: `--k: a` then `b` (no colon)
    assert_eq!(
        eval(&mut doc, "$('#x').style.getPropertyValue('--k')"),
        "\"a\""
    );
    assert_eq!(eval(&mut doc, "$('#x').style.length"), "3");
    assert_eq!(eval(&mut doc, "$('#x').style[1]"), "\"width\"");
    assert_eq!(eval(&mut doc, "$('#x').style.fontSize"), "\"\"");

    // a write replaces the name, goes last, and restyles
    eval(&mut doc, "$('#x').style.backgroundColor = 'rgb(1, 2, 3)'");
    eval(&mut doc, "$('#x').style.color = 'blue'");
    assert_eq!(
        attr(&doc).as_deref(),
        Some("width: 50px !important; --k: a; background-color: rgb(1, 2, 3); color: blue;")
    );
    doc.pump(&mut m());
    let cs = doc.computed_style(x).unwrap();
    assert_eq!(cs.background_color, rwg_value::Color::rgb(1, 2, 3));
    assert_eq!(cs.color, rwg_value::Color::rgb(0, 0, 255));
    assert_eq!(doc.box_of(x).unwrap().w, 50.0);

    eval(&mut doc, "$('#x').style.setProperty('width', '70px')");
    eval(
        &mut doc,
        "$('#x').style.setProperty('background', 'url(\"a;b.png\")')",
    );
    assert_eq!(
        eval(&mut doc, "$('#x').style.background"),
        "\"url(\\\"a;b.png\\\")\""
    );
    assert_eq!(
        eval(&mut doc, "$('#x').style.removeProperty('color')"),
        "\"blue\""
    );
    eval(&mut doc, "$('#x').style.backgroundColor = ''");
    eval(&mut doc, "$('#x').style.removeProperty('--k')");
    assert_eq!(
        attr(&doc).as_deref(),
        Some("width: 70px; background: url(\"a;b.png\");")
    );
    doc.pump(&mut m());
    assert_eq!(
        doc.box_of(x).unwrap().w,
        70.0,
        "no longer important, still inline"
    );

    // `cssText` and `el.style = ...` replace it all; empty removes the attribute
    eval(&mut doc, "$('#x').style.cssText = 'height: 5px'");
    assert_eq!(attr(&doc).as_deref(), Some("height: 5px;"));
    eval(&mut doc, "$('#x').style = 'opacity:.5'");
    assert_eq!(eval(&mut doc, "$('#x').style.cssText"), "\"opacity: .5;\"");
    eval(&mut doc, "$('#x').style.opacity = null");
    assert_eq!(attr(&doc), None);
    doc.pump(&mut m());
    assert_eq!(doc.box_of(x).unwrap().w, 10.0, "the sheet's width again");
}

/// `MutationObserver` (ADR-0179): attributes (filter, old value), child
/// lists (added / removed / siblings, moves, `innerHTML`, `textContent`),
/// character data, `subtree`, changes made from Rust, a callback that
/// changes more, `takeRecords` and `disconnect`; nothing unobserved.
#[cfg(feature = "script")]
#[test]
fn script_mutation_observer_reports_what_changed() {
    let mut doc = Document::new();
    doc.load_html(
        "<div id=a class=x><p id=p1>one</p><p id=p2>two</p></div><div id=b></div>\
         <div id=far></div>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    eval(
        &mut doc,
        "globalThis.log = [];
         const fmt = r => r.type + ' ' + (r.target.id || r.target.textContent) +
           (r.attributeName ? ' ' + r.attributeName : '') +
           (r.oldValue !== null ? ' old=' + r.oldValue : '') +
           (r.addedNodes.length ? ' +' + r.addedNodes.map(n => n.id || n.textContent).join('|') : '') +
           (r.removedNodes.length ? ' -' + r.removedNodes.length : '') +
           (r.previousSibling ? ' after=' + r.previousSibling.id : '') +
           (r.nextSibling ? ' before=' + r.nextSibling.id : '');
         globalThis.mo = new MutationObserver((rs, o) => {
           if (o !== mo) log.push('wrong observer');
           for (const r of rs) log.push(fmt(r));
         });
         mo.observe($('#a'), { attributeFilter: ['class'], attributeOldValue: true,
                               childList: true, subtree: true, characterData: true });",
    );
    let take = |doc: &mut Document| {
        let s = doc.eval_script("log.splice(0).join(', ')").unwrap();
        s.trim_matches('"').to_string()
    };
    // one turn's changes come in one callback, after the turn
    eval(
        &mut doc,
        "$('#a').classList.add('y'); $('#a').setAttribute('title', 't');
         $('#p1').setAttribute('class', 'q'); log.push('sync')",
    );
    assert_eq!(
        take(&mut doc),
        "sync, attributes a class old=x, attributes p1 class"
    );
    // a move out of the subtree and back in; an append from elsewhere
    eval(
        &mut doc,
        "$('#b').appendChild($('#p1')); $('#a').insertBefore($('#p1'), $('#p2'));
         $('#a').appendChild(document.createElement('i'))",
    );
    assert_eq!(
        take(&mut doc),
        "childList a -1 before=p2, childList a +p1 before=p2, childList a + after=p2"
    );
    // a text node's text (from Rust: scripts have no text nodes), and the
    // children `textContent` replaces
    let p2 = doc.query("#p2").unwrap();
    let t2 = doc.dom().children(p2).next().unwrap();
    doc.set_text(t2, "TWO");
    eval(&mut doc, "$('#p1').textContent = 'uno'");
    assert_eq!(take(&mut doc), "characterData TWO, childList p1 +uno -1");
    eval(
        &mut doc,
        "$('#p2').innerHTML = '<b id=bb>x</b>'; $('#p1').remove()",
    );
    assert_eq!(
        take(&mut doc),
        "childList p2 +bb -1, childList a -1 before=p2"
    );
    // from Rust: delivered after the pump
    let a = doc.query("#a").unwrap();
    doc.set_attribute(a, "class", "z");
    doc.set_attribute(doc.query("#far").unwrap(), "class", "unwatched");
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "attributes a class old=x y");
    // a callback that changes more is answered too
    eval(
        &mut doc,
        "globalThis.mo2 = new MutationObserver(() => { if (!$('#a').hasAttribute('class')) return;
           $('#a').removeAttribute('class'); });
         mo2.observe($('#a'), { attributes: true });
         $('#a').setAttribute('class', 'again')",
    );
    assert_eq!(
        take(&mut doc),
        "attributes a class old=z, attributes a class old=again"
    );
    // takeRecords empties the queue; disconnect stops it
    eval(
        &mut doc,
        "mo2.disconnect(); $('#a').setAttribute('class', 'k'); globalThis.tr = mo.takeRecords().length",
    );
    assert_eq!(eval(&mut doc, "tr"), "1");
    assert_eq!(take(&mut doc), "");
    eval(
        &mut doc,
        "mo.disconnect(); $('#a').setAttribute('class', 'gone')",
    );
    assert_eq!(take(&mut doc), "");
    assert!(doc.inner.borrow().mutation_watch.is_empty());
    // options that select nothing throw
    assert!(
        doc.eval_script("new MutationObserver(() => {}).observe($('#a'), {})")
            .is_err()
    );
}

/// Child-list records capture immediate neighbors at each step of a
/// move. A text node or comment between elements is a neighbor too.
#[cfg(feature = "script")]
#[test]
fn script_mutation_observer_move_keeps_non_element_neighbors() {
    let mut doc = Document::new();
    doc.load_html("<main><div>text<b></b><!--note--><i></i></div></main><aside></aside>");
    doc.pump(&mut m());
    doc.eval_script(
        "globalThis.mo = new MutationObserver(() => {});
         mo.observe($('main'), { childList: true, subtree: true })",
    )
    .unwrap();
    let parent = doc.query("div").unwrap();
    let kids: Vec<_> = doc.dom().children(parent).collect();
    let [text, b, comment, i] = kids[..] else {
        panic!("expected four children");
    };
    let aside = doc.query("aside").unwrap();
    doc.insert_element_before(aside, "span", None).unwrap();
    assert!(doc.move_child_before(parent, b, None));
    assert!(doc.move_child_before(parent, b, Some(text)));
    let d = doc.inner.borrow();
    let records = &d.mutation_log;
    assert_eq!(records.len(), 4);
    for (r, (prev, next)) in records.iter().zip([
        (Some(text), Some(comment)),
        (Some(i), None),
        (Some(i), None),
        (None, Some(text)),
    ]) {
        assert_eq!(r.target, parent);
        assert_eq!((r.prev, r.next), (prev, next));
    }
    assert_eq!(records[0].removed, [b]);
    assert_eq!(records[1].added, [b]);
    assert_eq!(records[2].removed, [b]);
    assert_eq!(records[3].added, [b]);
}

/// `ResizeObserver` (ADR-0179): the first `observe` reports, a change of
/// size reports, an unchanged relayout doesn't; content and border boxes;
/// a second observer of the same element gets its own first report;
/// `display: none` reports zeros; `unobserve`.
#[cfg(feature = "script")]
#[test]
fn script_resize_observer_reports_size_changes() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(
        "<style>body{margin:0} #r{width:100px;height:20px;padding:3px;border:2px solid}</style>\
         <div id=r></div><div id=o></div>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    eval(
        &mut doc,
        "globalThis.log = [];
         globalThis.ro = new ResizeObserver(es => { for (const e of es) log.push('A ' + e.target.id + ' ' +
           [e.contentRect.x, e.contentRect.width, e.contentRect.height,
            e.borderBoxSize[0].inlineSize, e.contentBoxSize[0].blockSize].join()); });
         ro.observe($('#r'));",
    );
    let take = |doc: &mut Document| {
        let s = doc.eval_script("log.splice(0).join(', ')").unwrap();
        s.trim_matches('"').to_string()
    };
    assert_eq!(take(&mut doc), "", "after a layout, not at once");
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "A r 3,100,20,110,20");
    // a relayout that leaves it be: nothing
    let o = doc.query("#o").unwrap();
    doc.set_attribute(o, "style", "height:50px");
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "");
    // a resize
    eval(&mut doc, "$('#r').style.width = '150px'");
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "A r 3,150,20,160,20");
    // a second observer starts with its own report; the first hears nothing
    eval(
        &mut doc,
        "globalThis.ro2 = new ResizeObserver(es => log.push('B ' + es[0].contentRect.width));
         ro2.observe($('#r'))",
    );
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "B 150");
    eval(
        &mut doc,
        "ro.unobserve($('#r')); $('#r').style.display = 'none'",
    );
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "B 0");
    eval(&mut doc, "ro2.disconnect(); $('#r').style.display = ''");
    doc.pump(&mut m());
    assert_eq!(take(&mut doc), "");
    assert!(doc.inner.borrow().resize_watch.is_empty());
}

/// `el.focus()` / `el.blur()` (ADR-0181): applied once the script's turn
/// ends; the ring (`:focus-visible`) only when the last input was a key;
/// a non-focusable element is left alone. Tab skips what isn't rendered:
/// `display: none`, `visibility: hidden`.
#[cfg(feature = "script")]
#[test]
fn script_focus_and_blur_and_tab_skips_hidden_controls() {
    let mut doc = Document::new();
    doc.load_html(
        "<button id=a>a</button><div id=plain>p</div>         <button id=gone style=display:none>g</button>         <div style=visibility:hidden><button id=hid>h</button></div><button id=b>b</button>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let id = |doc: &Document, s: &str| doc.query(s).unwrap();
    let (a, b) = (id(&doc, "#a"), id(&doc, "#b"));
    let ring = |doc: &Document, n| doc.dom().has_state(n, StateKind::FocusVisible);

    // after a pointer press: focus with no ring
    doc.pointer_down(
        Point::new(-50.0, -50.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.pointer_up(
        Point::new(-50.0, -50.0),
        MouseButton::Left,
        Modifiers::default(),
    );
    doc.eval_script("$('#b').focus()").unwrap();
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(b));
    assert!(!ring(&doc, b));
    // a non-focusable element: focus stays
    doc.eval_script("$('#plain').focus()").unwrap();
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(b));
    // after a key: the ring
    doc.key_down(
        NamedKey::Shift,
        Code::ShiftLeft,
        Modifiers::default(),
        false,
    );
    doc.eval_script("$('#a').focus()").unwrap();
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(a));
    assert!(ring(&doc, a));
    // blur another element does nothing; its own blur clears focus
    doc.eval_script("$('#b').blur()").unwrap();
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), Some(a));
    doc.eval_script("$('#a').blur()").unwrap();
    doc.pump(&mut mm);
    assert_eq!(doc.focused(), None);

    // Tab: a, then b; never the hidden ones
    let mut seen = Vec::new();
    for _ in 0..4 {
        doc.key_down(NamedKey::Tab, Code::Tab, Modifiers::default(), false);
        doc.pump(&mut mm);
        seen.push(doc.focused().unwrap());
    }
    assert_eq!(seen, vec![a, b, a, b]);
}

/// An observer's first report comes after the elements' native properties
/// reach the script: a `ResizeObserver` callback on a just-loaded
/// `<textarea>` reads its `selectionStart` (ADR-0179).
#[cfg(feature = "textarea")]
#[cfg(feature = "script")]
#[test]
fn an_observer_s_first_report_sees_native_properties() {
    let mut doc = Document::new();
    doc.load_html(
        "<textarea id=t>hello</textarea><script>globalThis.seen = [];         new ResizeObserver(() => seen.push(typeof document.querySelector('#t').selectionStart))         .observe(document.querySelector('#t'));</script>",
    );
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("seen.join()").unwrap(), "\"number\"");
}

/// Shortcuts work on any layout (ADR-0190): Ctrl+A selects all whether the
/// layout types `a` there or `ф` (the physical `KeyA`); on AZERTY the `a`
/// it types decides, not the key it's on.
#[cfg(feature = "textarea")]
#[test]
fn shortcuts_follow_the_letter_or_the_physical_key() {
    let mut doc = Document::new();
    doc.load_html("<textarea id=t>hello</textarea>");
    let mut mm = m();
    doc.pump(&mut mm);
    let t = doc.query("#t").unwrap();
    doc.set_focus(Some(t), true);
    doc.pump(&mut mm);
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let selection = |doc: &mut Document| {
        let a = doc.get_property(t, "selectionStart").unwrap().to_json();
        let b = doc.get_property(t, "selectionEnd").unwrap().to_json();
        (a, b)
    };
    let all = ("0".to_string(), "5".to_string());
    let caret_home = |doc: &mut Document, mm: &mut dyn TextMeasure| {
        doc.key_down(NamedKey::End, Code::End, Modifiers::default(), false);
        doc.pump(mm);
    };

    // Cyrillic: `ф` on KeyA
    caret_home(&mut doc, &mut mm);
    doc.key_down('ф', Code::KeyA, ctrl, false);
    doc.pump(&mut mm);
    assert_eq!(selection(&mut doc), all, "Ctrl+A by the physical key");
    // AZERTY: `a` on KeyQ selects all, `q` on KeyA doesn't
    caret_home(&mut doc, &mut mm);
    doc.key_down('a', Code::KeyQ, ctrl, false);
    doc.pump(&mut mm);
    assert_eq!(selection(&mut doc), all, "Ctrl+A by the letter typed");
    caret_home(&mut doc, &mut mm);
    doc.key_down('q', Code::KeyA, ctrl, false);
    doc.pump(&mut mm);
    assert_ne!(selection(&mut doc), all, "the letter typed wins");
}

/// The script's key constants (ADR-0190): `kbd.Key`, `kbd.Code`,
/// `kbd.Location` hold the W3C values an event carries, `kbd.KeyCode` its
/// `keyCode` (ADR-0232); a name that isn't there throws.
#[cfg(feature = "script")]
#[test]
fn script_has_key_constants() {
    let mut doc = Document::new();
    doc.load_html(
        "<input id=f><script>globalThis.log = [];\
         $('#f').addEventListener('keydown', e => log.push(\
           e.key === kbd.Key.Enter && e.code === kbd.Code.NumpadEnter\
           && e.location === kbd.Location.Numpad));</script>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    assert_eq!(eval(&mut doc, "kbd.Key.ArrowLeft"), "\"ArrowLeft\"");
    assert_eq!(eval(&mut doc, "kbd.Code.KeyA"), "\"KeyA\"");
    // the USB HID usage: page 7 (keyboard), usage 0x16
    assert_eq!(Code::KeyS.key_code(), 0x07_0016);
    assert_eq!(
        eval(&mut doc, "kbd.KeyCode.KeyS"),
        Code::KeyS.key_code().to_string()
    );
    assert_eq!(eval(&mut doc, "kbd.KeyCode.Unidentified"), "0");
    assert_eq!(eval(&mut doc, "kbd.Location.Right"), "2");
    assert_eq!(
        eval(
            &mut doc,
            "try { kbd.Key.Entr; 'no' } catch (e) { e instanceof TypeError }"
        ),
        "true",
        "a typo throws"
    );
    assert_eq!(eval(&mut doc, "Object.isFrozen(kbd)"), "true");
    assert_eq!(
        eval(&mut doc, "JSON.stringify(kbd.Location)"),
        "\"{\\\"Standard\\\":0,\\\"Left\\\":1,\\\"Right\\\":2,\\\"Numpad\\\":3}\""
    );
    let f = doc.query("#f").unwrap();
    doc.set_focus(Some(f), true);
    doc.key_down(
        NamedKey::Enter,
        Code::NumpadEnter,
        Modifiers::default(),
        false,
    );
    doc.pump(&mut m());
    assert_eq!(eval(&mut doc, "log.join()"), "\"true\"");

    // `keyCode` is the physical key as a number: Ctrl+S on a Cyrillic
    // layout types a Cyrillic letter, its `keyCode` is still `KeyS`'s
    eval(
        &mut doc,
        "globalThis.codes = []; $('#f').addEventListener('keydown', e => codes.push(\
           e.keyCode === kbd.KeyCode.KeyS && e.detail.keyCode === e.keyCode\
           && typeof e.keyCode === 'number'))",
    );
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    doc.key_down('\u{44b}', Code::KeyS, ctrl, false);
    doc.pump(&mut m());
    assert_eq!(eval(&mut doc, "codes.join()"), "\"true\"");
}

/// Before its behavior attaches (a page script, before the first pump), a
/// `<textarea>`'s `value` is its text, or what a script assigned; the
/// behavior then starts from the same.
#[cfg(feature = "script")]
#[test]
fn a_textarea_value_before_its_behavior_attaches() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(200.0, 200.0));
    doc.load_html("<textarea id=t>abc</textarea>");
    let value = |doc: &mut Document| {
        doc.eval_script("document.querySelector('#t').value")
            .unwrap()
    };
    assert_eq!(value(&mut doc), "\"abc\"", "its text");
    doc.eval_script("document.querySelector('#t').value = 'x'")
        .unwrap();
    assert_eq!(value(&mut doc), "\"x\"", "what was assigned");
    doc.pump(&mut m());
    assert_eq!(value(&mut doc), "\"x\"", "the behavior took it");
}

/// `el.checked` / `el.indeterminate` (ADR-0056, ADR-0166): they read the
/// state and set it without `input` / `change`, a radio clearing its
/// group; a page's own script sets them before the behaviors attach.
#[cfg(feature = "script")]
#[test]
fn checked_and_indeterminate_from_script() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.load_html(
        "<input type=checkbox id=c><input type=checkbox id=early>\
         <input type=radio name=g id=r1 checked><input type=radio name=g id=r2>\
         <script>window.log = [];\
         $('#early').checked = true;\
         window.before = $('#early').checked;\
         for (const e of $$('input')) {\
           e.on('input', () => log.push('input'));\
           e.on('change', () => log.push('change'));\
         }</script>",
    );
    doc.pump(&mut m());
    let eval = |doc: &mut Document, js: &str| doc.eval_script(js).unwrap();
    assert_eq!(eval(&mut doc, "before"), "true", "before the behavior");
    assert_eq!(eval(&mut doc, "$('#early').checked"), "true", "it took it");
    let c = doc.query("#c").unwrap();
    assert_eq!(eval(&mut doc, "$('#c').checked"), "false");
    doc.dispatch_dom_event(c, EventKind::Click);
    doc.pump(&mut m());
    assert_eq!(eval(&mut doc, "$('#c').checked"), "true", "a click");
    assert_eq!(eval(&mut doc, "log.join()"), "\"input,change\"");

    eval(
        &mut doc,
        "log.length = 0; $('#c').checked = false; $('#c').indeterminate = 1",
    );
    doc.pump(&mut m());
    assert!(!doc.dom().has_state(c, StateKind::Checked));
    assert!(doc.dom().has_state(c, StateKind::Indeterminate));
    assert_eq!(eval(&mut doc, "$('#c').indeterminate"), "true");
    eval(&mut doc, "$('#r2').checked = true");
    doc.pump(&mut m());
    assert_eq!(
        eval(&mut doc, "[$('#r1').checked, $('#r2').checked].join()"),
        "\"false,true\"",
        "the group"
    );
    assert_eq!(
        eval(&mut doc, "log.join()"),
        "\"\"",
        "no events from script"
    );
}

/// `el.checked = v` takes `v` as JS converts it to a boolean (ADR-0166):
/// numbers by zero, strings by emptiness, `null` / `undefined` false,
/// objects true.
#[cfg(feature = "script")]
#[test]
fn checked_takes_a_value_as_js_converts_it() {
    let mut doc = Document::new();
    doc.load_html("<input type=checkbox id=c>");
    doc.pump(&mut m());
    for (js, on) in [
        ("1", true),
        ("0", false),
        ("2.5", true),
        ("0.0", false),
        ("2 ** 40", true),
        ("'yes'", true),
        ("''", false),
        ("null", false),
        ("undefined", false),
        ("({})", true),
        ("[]", true),
    ] {
        doc.eval_script(&format!("$('#c').checked = {js}")).unwrap();
        doc.pump(&mut m());
        assert_eq!(
            doc.eval_script("$('#c').checked").unwrap(),
            on.to_string(),
            "{js}"
        );
    }
}

/// `stopImmediatePropagation()` stops the element's other listeners and
/// the bubbling; a listener that throws doesn't stop the next one.
#[cfg(feature = "script")]
#[test]
fn stop_immediate_propagation_and_a_throwing_listener() {
    let mut doc = Document::new();
    doc.load_html(
        "<div id=p><button id=a>a</button><button id=b>b</button></div>\
         <script>window.log = [];\
         $('#p').addEventListener('click', () => log.push('p'));\
         $('#a').addEventListener('click', e => { log.push('a1'); e.stopImmediatePropagation(); });\
         $('#a').addEventListener('click', () => log.push('a2'));\
         $('#b').addEventListener('click', () => { log.push('b1'); throw new Error('x'); });\
         $('#b').addEventListener('click', () => log.push('b2'));</script>",
    );
    doc.pump(&mut m());
    let a = doc.query("#a").unwrap();
    doc.dispatch_dom_event(a, EventKind::Click);
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("log.join()").unwrap(), "\"a1\"");
    doc.eval_script("log.length = 0").unwrap();
    let b = doc.query("#b").unwrap();
    doc.dispatch_dom_event(b, EventKind::Click);
    doc.pump(&mut m());
    assert_eq!(doc.eval_script("log.join()").unwrap(), "\"b1,b2,p\"");
}

/// A script that throws or doesn't parse comes back as an error saying
/// which, with the script's message.
#[cfg(feature = "script")]
#[test]
fn a_scripts_error_says_what_went_wrong() {
    let mut doc = Document::new();
    doc.load_html("<p>x</p>");
    let thrown = doc.eval_script("throw new Error('boom')").unwrap_err();
    assert!(
        matches!(thrown, rwg_script::ScriptError::Exception { .. }),
        "{thrown:?}"
    );
    let text = thrown.to_string();
    assert!(
        text.starts_with("JS exception:") && text.contains("boom"),
        "{text}"
    );
    let broken = doc.eval_script("let = ;").unwrap_err().to_string();
    assert!(
        broken.starts_with("JS exception:") || broken.starts_with("compile error:"),
        "{broken}"
    );
    assert!(
        broken.contains("SyntaxError") || broken.contains("expected"),
        "{broken}"
    );
    let native = rwg_script::ScriptError::Native("gone".into()).to_string();
    assert_eq!(native, "native error: gone");
    assert_eq!(
        rwg_script::ScriptError::Compile("bad".into()).to_string(),
        "compile error: bad"
    );
}

/// A `<form>`'s `value` from script (ADR-0189): numbers as numbers, text
/// that isn't one as text, a checked radio without a `value` as `true`;
/// set back, a checkbox takes a number or a word, an object key that's
/// a number names a field too, names the form doesn't have are ignored.
#[cfg(feature = "script")]
#[test]
fn a_forms_value_from_script() {
    let mut doc = Document::new();
    doc.load_html(
        "<form id=f><input name=n type=number value=2.5>\
         <input name=t type=number value=abc><input name=e type=number>\
         <input name=r type=radio><input name=r type=radio checked>\
         <input name=c type=checkbox><input name=d type=checkbox>\
         <input name=7 value=x><button name=b>go</button></form>",
    );
    doc.pump(&mut m());
    // `is(js)`: the form's value, as JSON, is `js` (JS puts integer keys
    // first)
    let is = |doc: &mut Document, json: &str| {
        doc.eval_script(&format!("JSON.stringify($('#f').value) === '{json}'"))
            .unwrap()
    };
    assert_eq!(
        is(
            &mut doc,
            r#"{"7":"x","n":2.5,"t":"abc","e":null,"r":true,"c":false,"d":false}"#
        ),
        "true"
    );
    doc.eval_script("$('#f').value = { c: 1, d: 'yes', 7: 'y', n: 3, nope: 1 }")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        is(
            &mut doc,
            r#"{"7":"y","n":3,"t":"abc","e":null,"r":true,"c":true,"d":true}"#
        ),
        "true"
    );
    doc.eval_script("$('#f').value = { c: 0, d: 'false' }")
        .unwrap();
    doc.pump(&mut m());
    assert_eq!(
        is(
            &mut doc,
            r#"{"7":"y","n":3,"t":"abc","e":null,"r":true,"c":false,"d":false}"#
        ),
        "true"
    );
}

/// `classList` as the DOM's: `toggle(c, force)` sets it as `force` says
/// and answers whether it's on; `add` / `remove` take several.
#[cfg(feature = "script")]
#[test]
fn class_list_toggle_takes_force() {
    let mut doc = Document::new();
    doc.load_html("<p id=a></p>");
    doc.pump(&mut m());
    let r = doc
        .eval_script(
            "const a = document.querySelector('#a');
             const out = [];
             out.push(a.classList.toggle('x', false), a.classList.contains('x'));
             out.push(a.classList.toggle('y', true), a.classList.toggle('y', true));
             out.push(a.classList.contains('y'), a.classList.toggle('y'));
             a.classList.add('p', 'q');
             out.push(a.className);
             a.classList.remove('p', 'q');
             out.push(a.className);
             out.join(' ')",
        )
        .unwrap();
    assert_eq!(r, "\"false false true true true false p q \"");
}

#[cfg(feature = "script")]
#[test]
fn delegated_on_matches_dynamic_descendants_and_binds_the_item() {
    let mut doc = Document::new();
    doc.load_html(
        "<div id=scope><button class=command id=b><span id=label>Go</span></button></div>",
    );
    doc.pump(&mut m());
    doc.eval_script(
        "globalThis.hits = [];
         document.on('click', '#scope > .command', function(e) {
           hits.push(this.id + ':' + e.target.id + ':' + (e.currentTarget === document));
         });",
    )
    .unwrap();
    let label = doc.query("#label").unwrap();
    doc.dispatch_event(Event::new(EventKind::Click, label));
    doc.eval_script("$('#scope').innerHTML = '<button class=command id=new>New</button>'")
        .unwrap();
    let next = doc.query("#new").unwrap();
    doc.dispatch_event(Event::new(EventKind::Click, next));
    assert_eq!(
        doc.eval_script("hits.join('|')").unwrap(),
        "\"b:label:true|new:new:true\""
    );
}

#[cfg(feature = "script")]
#[test]
fn delegated_on_once_ignores_nonmatches_and_off_removes_the_subscription() {
    let mut doc = Document::new();
    doc.load_html("<div class=outside><div id=scope><button id=b class=command>Go</button><span id=other>Other</span></div></div>");
    doc.pump(&mut m());
    doc.eval_script(
        "globalThis.hits = [];
         const scope = $('#scope');
         scope.on('click', '.command', function() { hits.push('once:' + this.id); }, {once:true});
         scope.on('click', '.outside', function() { hits.push('outside'); });
         const removed = scope.on('click', '.command', function() { hits.push('removed'); });
         scope.off(removed);",
    )
    .unwrap();
    for id in ["#other", "#b", "#b"] {
        let node = doc.query(id).unwrap();
        doc.dispatch_event(Event::new(EventKind::Click, node));
    }
    assert_eq!(doc.eval_script("hits.join('|')").unwrap(), "\"once:b\"");
}

#[cfg(feature = "script")]
#[test]
fn delegated_on_validates_selectors_and_preserves_capture_cancellation() {
    let mut doc = Document::new();
    doc.load_html("<div id=scope><button id=b>Go</button></div>");
    doc.pump(&mut m());
    assert_eq!(
        doc.eval_script("(() => { try { document.on('click', '[', () => {}); return false; } catch(e) { return e instanceof SyntaxError; } })()")
            .unwrap(),
        "true"
    );
    doc.eval_script(
        "globalThis.order = [];
         $('#b').on('click', () => order.push('target'));
         document.on('click', '#b', function(e) { order.push('capture'); e.preventDefault(); }, {capture:true});",
    )
    .unwrap();
    let button = doc.query("#b").unwrap();
    assert!(doc.dispatch_event(Event::new(EventKind::Click, button)));
    assert_eq!(
        doc.eval_script("order.join('|')").unwrap(),
        "\"capture|target\""
    );
}
