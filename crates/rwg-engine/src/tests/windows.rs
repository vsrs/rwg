//! Engine tests: the host's windows (ADR-0214) on a test platform - the
//! queue, the main window, the close policy. Each test runs on a thread of
//! its own, so it has a fresh window table.

use super::*;
use crate::window::{self, Platform, QuitWhen, Window, WindowError, WindowSpec};
use std::collections::HashMap;

#[cfg(feature = "system-dialogs")]
mod system_dialogs;

/// Keeps the documents it's given; closes at once.
#[derive(Default)]
struct TestPlatform {
    docs: RefCell<HashMap<Window, Document>>,
    log: RefCell<Vec<String>>,
    quit: Cell<bool>,
    /// `open` fails
    refuse: Cell<bool>,
    /// the specs windows opened with
    specs: RefCell<Vec<WindowSpec>>,
    #[cfg(feature = "system-dialogs")]
    dialogs: system_dialogs::Backend,
}

impl Platform for TestPlatform {
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &self,
        _: Window,
        kind: crate::system_dialogs::FileDialogKind,
        options: &crate::system_dialogs::FileDialogOptions,
    ) -> crate::system_dialogs::FileDialogResult {
        self.dialogs
            .calls
            .borrow_mut()
            .push((kind, options.clone()));
        self.dialogs.result.borrow().clone()
    }
    #[cfg(feature = "system-dialogs")]
    fn file_dialog_async(
        &self,
        _: Window,
        kind: crate::system_dialogs::FileDialogKind,
        options: crate::system_dialogs::FileDialogOptions,
        done: crate::system_dialogs::FileDialogCompletion,
    ) {
        self.dialogs.calls.borrow_mut().push((kind, options));
        if self.dialogs.immediate.get() {
            let result = self.dialogs.result.borrow().clone();
            done(result);
        } else {
            self.dialogs.pending.borrow_mut().push(done);
        }
    }
    #[cfg(feature = "system-dialogs")]
    fn cancel_file_dialog(&self, _: Window) {
        self.dialogs.cancelled.set(self.dialogs.cancelled.get() + 1);
    }
    fn open(&self, w: Window, doc: Document, spec: &WindowSpec) -> Result<(), String> {
        if self.refuse.get() {
            return Err("no room".into());
        }
        self.specs.borrow_mut().push(spec.clone());
        self.log
            .borrow_mut()
            .push(format!("open {}", doc.title().unwrap_or_default()));
        self.docs.borrow_mut().insert(w, doc);
        Ok(())
    }
    fn close(&self, w: Window) {
        let doc = self.docs.borrow_mut().remove(&w);
        if let Some(doc) = doc {
            self.log
                .borrow_mut()
                .push(format!("close {}", doc.title().unwrap_or_default()));
        }
        window::window_destroyed(w);
    }
    fn show(&self, _: Window, visible: bool) {
        self.log.borrow_mut().push(format!("show {visible}"));
    }
    fn focus(&self, _: Window) {
        self.log.borrow_mut().push("focus".into());
    }
    fn with_document(
        &self,
        w: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> Result<(), WindowError> {
        let mut doc = self.docs.borrow_mut().remove(&w).ok_or(WindowError::Busy)?;
        f(&mut doc);
        self.docs.borrow_mut().insert(w, doc);
        Ok(())
    }
    fn quit(&self) {
        self.quit.set(true);
    }
}

fn install() -> Rc<TestPlatform> {
    let p = Rc::new(TestPlatform::default());
    window::set_platform(p.clone());
    p
}

#[test]
#[cfg(feature = "script")]
fn lifecycle_close_hooks_precede_js_and_a_rust_veto_short_circuits_it() {
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let rust_veto = Rc::new(Cell::new(true));
    let js_veto = Rc::new(Cell::new(true));
    let app_veto = Rc::new(Cell::new(true));
    let record = log.clone();
    let js_flag = js_veto.clone();
    let own = log.clone();
    let own_flag = rust_veto.clone();
    let unload = log.clone();
    let closed = log.clone();
    let w = Window::builder()
        .expose("record", move |_, args| { record.borrow_mut().push(args[0].to_string()); Ok(rwg_value::Value::Undefined) })
        .expose("veto", move |_, _| Ok(rwg_value::Value::Bool(js_flag.get())))
        .on_close_requested(move |_, _| { own.borrow_mut().push("rust own".into()); !own_flag.get() })
        .on_event(EventKind::DocumentUnload, move |_, _| unload.borrow_mut().push("rust unload".into()))
        .on_closed(move |_| closed.borrow_mut().push("rust closed".into()))
        .html("<script>document.on('document-unload-request',e=>{record('js request '+e.reason);if(veto())e.preventDefault();});document.on('unload',()=>record('js unload'));</script>")
        .open();
    let app = log.clone();
    let app_flag = app_veto.clone();
    window::on_close_requested(move |_| {
        app.borrow_mut().push("rust app".into());
        !app_flag.get()
    });
    w.request_close();
    assert_eq!(&*log.borrow(), &["rust own"]);
    assert!(w.is_open());
    log.borrow_mut().clear();
    rust_veto.set(false);
    w.request_close();
    assert_eq!(&*log.borrow(), &["rust own", "rust app"]);
    assert!(w.is_open());
    log.borrow_mut().clear();
    app_veto.set(false);
    w.request_close();
    assert_eq!(&*log.borrow(), &["rust own", "rust app", "js request 1"]);
    assert!(w.is_open());
    log.borrow_mut().clear();
    js_veto.set(false);
    w.request_close();
    assert_eq!(
        &*log.borrow(),
        &[
            "rust own",
            "rust app",
            "js request 1",
            "rust unload",
            "js unload",
            "rust closed"
        ]
    );
    assert!(!w.is_open());
}

#[test]
fn lifecycle_multi_window_veto_never_sends_final_notifications_early() {
    let p = install();
    let finals = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let a_final = finals.clone();
    let b_final = finals.clone();
    let refuse = Rc::new(Cell::new(true));
    let refusal = refuse.clone();
    let a = Window::builder()
        .html("<p>A</p>")
        .on_event(EventKind::DocumentUnload, move |_, _| {
            a_final.borrow_mut().push("A")
        })
        .open();
    let b = Window::builder()
        .html("<p>B</p>")
        .on_close_requested(move |_, _| !refusal.get())
        .on_event(EventKind::DocumentUnload, move |_, _| {
            b_final.borrow_mut().push("B")
        })
        .open();
    a.request_close();
    assert!(a.is_open() && b.is_open());
    assert!(finals.borrow().is_empty());
    refuse.set(false);
    a.request_close();
    assert!(!a.is_open() && !b.is_open());
    let mut got = finals.borrow().clone();
    got.sort();
    assert_eq!(got, ["A", "B"]);
    assert!(p.quit.get());
}

#[test]
#[cfg(feature = "script")]
fn lifecycle_force_close_keeps_the_existing_no_veto_contract() {
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = log.clone();
    let w=Window::builder()
        .expose("record",move |_,args| {record.borrow_mut().push(args[0].to_string());Ok(rwg_value::Value::Undefined)})
        .on_close_requested(|_,_| panic!("forced close must not ask"))
        .html("<script>document.on('closerequest',()=>record('unexpected request'));document.on('beforeunload',()=>record('unexpected legacy event'));document.on('document-before-unload',()=>record('unexpected legacy alias'));document.on('unload',e=>{record('unload '+e.reason);e.preventDefault();});</script>")
        .open();
    w.close();
    w.close();
    assert!(!w.is_open());
    assert_eq!(&*log.borrow(), &["unload 1"]);
}

fn open(title: &str) -> Window {
    Window::builder().title(title).html("<p>x</p>").open()
}

#[cfg(feature = "clipboard-watch")]
#[test]
fn clipboard_change_reaches_each_live_window_on_its_next_pump() {
    let a = open("a");
    let b = open("b");
    let closed = open("closed");
    let calls = Rc::new(RefCell::new(Vec::new()));
    for w in [a, b, closed] {
        let calls = calls.clone();
        w.with_document(|doc| {
            let body = doc.body();
            doc.on_window(crate::EventKind::ClipboardChange, move |_, e| {
                assert_eq!(e.target, body);
                assert!(e.at_window && e.bubbles && !e.cancelable);
                assert!(matches!(e.data, crate::events::EventData::None));
                calls.borrow_mut().push(w);
            });
        })
        .unwrap();
    }
    a.with_document(|_| window::clipboard_changed()).unwrap();
    assert!(calls.borrow().is_empty());
    closed.close();
    let later = open("later");
    for w in [a, b, later] {
        w.with_document(|doc| doc.pump(&mut crate::CrudeText))
            .unwrap();
    }
    assert_eq!(*calls.borrow(), [a, b]);
}

#[cfg(all(feature = "clipboard-watch", feature = "script"))]
#[test]
fn clipboard_change_uses_the_standard_script_event_path() {
    let w = open("script");
    w.with_document(|doc| {
        doc.eval_script(
            "let seen = 0; window.on('clipboardchange', e => {
            if (e.currentTarget === window && e.type === 'clipboardchange' && !e.cancelable) seen++;
        })",
        )
        .unwrap();
        window::clipboard_changed();
        doc.pump(&mut crate::CrudeText);
        assert_eq!(doc.eval_script("seen").unwrap(), "1");
    })
    .unwrap();
}

#[test]
fn a_window_opened_before_the_platform_is_made_once_it_comes() {
    let ready = Rc::new(Cell::new(false));
    let r = ready.clone();
    let w = Window::builder()
        .html("<title>Page</title><p id=p>x</p>")
        .on_ready(move |_, doc| r.set(doc.query("#p").is_some()))
        .open();
    assert!(ready.get(), "on_ready ran on the loaded page");
    assert!(w.is_open() && w.is_main(), "the first window is main");
    // its document works before the native window exists
    assert_eq!(
        w.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Page")
    );

    let p = install();
    assert_eq!(*p.log.borrow(), ["open Page"]);
    assert_eq!(
        w.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Page")
    );
    assert_eq!(window::windows(), [w]);
}

#[test]
fn the_builder_title_is_given_to_the_page() {
    let p = install();
    let w = Window::builder()
        .title("Given")
        .html("<title>Own</title>")
        .open();
    assert_eq!(*p.log.borrow(), ["open Given"]);
    w.set_title("Later");
    w.with_document(|d| d.pump(&mut m())).unwrap();
    assert_eq!(
        w.with_document(|d| d.title()).unwrap().as_deref(),
        Some("Later")
    );
}

#[test]
fn post_runs_at_the_next_frame_and_operations_wait_for_the_stack() {
    let p = install();
    let a = open("A");
    a.post(|d| d.set_title("posted"));
    assert_eq!(
        a.with_document(|d| d.title()).unwrap().as_deref(),
        Some("A")
    );
    a.with_document(|d| {
        assert!(d.needs_pump());
        d.pump(&mut m());
    })
    .unwrap();
    assert_eq!(
        a.with_document(|d| d.title()).unwrap().as_deref(),
        Some("posted")
    );

    // a window opened while a window procedure runs waits for it to end
    let guard = window::platform_enter();
    let b = open("B");
    assert!(b.is_open());
    assert_eq!(p.log.borrow().len(), 1);
    drop(guard);
    assert_eq!(p.log.borrow().last().unwrap(), "open B");
}

#[test]
fn closing_the_main_window_asks_the_others_and_ends_the_loop() {
    let p = install();
    let main = open("Main");
    let keep = Rc::new(Cell::new(true));
    let k = keep.clone();
    let closed = Rc::new(Cell::new(0));
    let c = closed.clone();
    let editor = Window::builder()
        .title("Editor")
        .on_close_requested(move |_, _| !k.get())
        .on_closed(move |_| c.set(c.get() + 1))
        .open();

    // the editor refuses: nothing closes
    main.request_close();
    assert!(main.is_open() && editor.is_open());
    assert!(!p.quit.get());

    keep.set(false);
    main.request_close();
    assert!(!main.is_open() && !editor.is_open());
    assert_eq!(closed.get(), 1);
    assert!(p.quit.get() && window::quit_requested());
}

#[test]
fn close_asks_nothing_and_a_closed_main_window_takes_the_rest() {
    let p = install();
    let main = open("Main");
    let other = Window::builder()
        .title("Other")
        .on_close_requested(|_, _| false)
        .open();
    main.close();
    assert!(!other.is_open(), "closed with the main window, unasked");
    assert!(p.quit.get());
}

#[test]
fn the_last_window_policy_hands_main_on() {
    let p = install();
    window::set_quit_when(QuitWhen::LastWindowClosed);
    let a = open("A");
    let b = open("B");
    let c = open("C");
    a.close();
    assert!(b.is_main(), "the oldest left becomes main");
    assert!(!p.quit.get());
    c.close();
    b.close();
    assert!(p.quit.get());
}

#[test]
fn explicit_runs_on_without_windows_until_quit() {
    let p = install();
    window::set_quit_when(QuitWhen::Explicit);
    let a = open("A");
    a.close();
    assert!(!p.quit.get() && window::windows().is_empty());
    let b = open("B");
    assert!(b.is_main());
    window::quit();
    assert!(!b.is_open() && p.quit.get());
}

#[test]
fn the_applications_hook_can_refuse_any_window() {
    let _p = install();
    let a = open("A");
    let b = open("B");
    window::on_close_requested(move |w| w != b);
    b.request_close();
    assert!(b.is_open());
    a.request_close();
    // `a` is main: closing it asks `b` too, which the application refuses
    assert!(a.is_open());
}

#[test]
fn a_closed_windows_handle_never_reaches_a_later_one() {
    let _p = install();
    let a = open("A");
    let _keep = open("Keep");
    window::set_quit_when(QuitWhen::Explicit);
    a.close();
    let b = open("B");
    assert!(!a.is_open() && b.is_open());
    assert_eq!(a.with_document(|_| ()), Err(WindowError::Closed));
    assert_ne!(a, b);
}

#[test]
fn a_document_in_use_is_busy() {
    let _p = install();
    let a = open("A");
    let inner = a.with_document(|_| a.with_document(|_| ())).unwrap();
    assert_eq!(inner, Err(WindowError::Busy));
}

#[cfg(feature = "script")]
#[test]
fn an_exposed_function_knows_its_window_and_may_open_one() {
    let p = install();
    crate::host::expose("app.openChild", |call, _| {
        let parent = call.window().ok_or("no window")?;
        Window::builder().title("Child").owner(parent).open();
        Ok(rwg_value::Value::Bool(parent.is_main()))
    })
    .unwrap();
    let main = open("Main");
    let r = main
        .with_document(|d| d.eval_script("app.openChild()").unwrap())
        .unwrap();
    assert_eq!(r, "true");
    assert_eq!(window::windows().len(), 2);
    assert_eq!(p.log.borrow().last().unwrap(), "open Child");
}

/// The builder's options reach the platform's spec; `show`, `hide` and
/// `focus` reach the platform; `set_main` moves main; a platform that
/// can't open the window reports it and the window is gone.
#[test]
fn the_builders_options_and_the_handles_operations_reach_the_platform() {
    use rwg_diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticSink};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Recording(Mutex<Vec<String>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            if d.level >= DiagnosticLevel::Warn {
                self.0.lock().unwrap().push(d.message.to_string());
            }
        }
    }
    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let p = install();

    let a = Window::builder()
        .title("A")
        .html("<p>x</p>")
        .size_to_content(true)
        .select_popup_placement(crate::SelectPopupPlacement::Centered)
        .open();
    let b = open("B");
    let spec = p.specs.borrow()[0].clone();
    assert!(spec.size_to_content);
    assert_eq!(
        spec.select_popup_placement,
        crate::SelectPopupPlacement::Centered
    );
    // a platform without placement says nothing
    assert_eq!(a.placement(), None);

    p.log.borrow_mut().clear();
    a.hide();
    a.show();
    a.focus();
    window::run_pending();
    assert_eq!(*p.log.borrow(), ["show false", "show true", "focus"]);

    assert!(a.is_main() && !b.is_main());
    b.set_main();
    assert!(b.is_main() && !a.is_main());

    // a window the platform can't open: reported, and closed
    p.refuse.set(true);
    let c = open("C");
    window::run_pending();
    assert!(!c.is_open());
    assert!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .any(|m| m.contains("couldn't open: no room")),
        "{:?}",
        sink.0.lock().unwrap()
    );
    // its handle does nothing now
    c.post(|_| panic!("never runs"));
    c.set_main();
    assert_eq!(c.with_document(|_| ()).err(), Some(WindowError::Closed));
    assert_eq!(c.placement(), None);
    assert!(c.remote().is_none());
    assert_eq!(WindowError::Closed.to_string(), "the window is closed");
    assert_eq!(
        WindowError::Busy.to_string(),
        "the window's document is in use"
    );
}

/// A CSS function the window registers that can't be registered (a
/// built-in's name) is reported, and the window opens anyway.
#[test]
fn a_css_function_that_cant_be_registered_is_reported() {
    use rwg_css::functions::{
        CssEvalContext, CssEvaluator, CssExpectedType, CssFunction, CssFunctionCall,
        CssFunctionError,
    };
    use rwg_diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticSink};
    use std::sync::{Arc, Mutex};
    struct Null;
    impl CssFunction for Null {
        fn evaluate(
            &self,
            _: &CssFunctionCall,
            _: &mut CssEvaluator<'_>,
            _: CssExpectedType,
            _: &CssEvalContext,
        ) -> Result<rwg_value::Value, CssFunctionError> {
            Ok(rwg_value::Value::Null)
        }
    }
    #[derive(Default)]
    struct Recording(Mutex<Vec<String>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            if d.level >= DiagnosticLevel::Error {
                self.0.lock().unwrap().push(d.message.to_string());
            }
        }
    }
    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let w = Window::builder()
        .html("<p>x</p>")
        .css_function("rgb", Null)
        .open();
    assert!(w.is_open());
    let got = sink.0.lock().unwrap().clone();
    assert!(
        got.iter().any(|m| m.starts_with("css_function rgb:")),
        "{got:?}"
    );
}
