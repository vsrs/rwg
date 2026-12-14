//! Engine tests: what the thread's host gives every document (ADR-0213) -
//! CSS functions, behaviors, the application's style sheets. Each test runs
//! on a thread of its own, so it has a fresh host.

use super::*;
use rwg_css::functions::{
    CssEvalContext, CssEvaluator, CssExpectedType, CssFunction, CssFunctionCall, CssFunctionError,
};
use rwg_value::{Color, Value};

struct Fixed(Value);
impl CssFunction for Fixed {
    fn evaluate(
        &self,
        _: &CssFunctionCall,
        _: &mut CssEvaluator<'_>,
        _: CssExpectedType,
        _: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        Ok(self.0.clone())
    }
}

fn color_of(doc: &Document, sel: &str) -> Color {
    doc.computed_style(doc.query(sel).unwrap()).unwrap().color
}

#[test]
fn a_host_css_function_reaches_every_document_and_a_documents_own_wins() {
    let brand = Color::rgb(0x12, 0x34, 0x56);
    crate::host::register_css_function("brand", Fixed(Value::Color(brand))).unwrap();
    // a built-in, or a name taken, is refused
    assert!(crate::host::register_css_function("rgb", Fixed(Value::Null)).is_err());
    assert!(crate::host::register_css_function("brand", Fixed(Value::Null)).is_err());

    let page = "<style>#a { color: brand() }</style><div id=a>x</div>";
    let mut one = Document::new();
    one.load_html(page);
    one.pump(&mut m());
    assert_eq!(color_of(&one, "#a"), brand);

    // a document's own function of the name wins there, and only there
    let own = Color::rgb(0xaa, 0, 0);
    let mut two = Document::new();
    two.register_css_function("brand", Fixed(Value::Color(own)))
        .unwrap();
    two.load_html(page);
    two.pump(&mut m());
    assert_eq!(color_of(&two, "#a"), own);
    one.pump(&mut m());
    assert_eq!(color_of(&one, "#a"), brand);
}

#[test]
fn a_late_registration_restyles_the_live_documents() {
    let mut doc = Document::new();
    doc.load_html("<style>#a { color: late() }</style><div id=a>x</div>");
    doc.pump(&mut m());
    assert!(!doc.needs_pump());
    let late = Color::rgb(0, 0x80, 0);
    assert_ne!(color_of(&doc, "#a"), late, "unknown: dropped");

    crate::host::register_css_function("late", Fixed(Value::Color(late))).unwrap();
    assert!(doc.needs_pump(), "the host marks its documents dirty");
    doc.pump(&mut m());
    assert_eq!(color_of(&doc, "#a"), late);
}

#[test]
fn the_applications_css_comes_before_the_pages() {
    crate::host::add_css("p { color: #010203 } em { color: #0a0b0c }");
    let mut doc = Document::new();
    doc.load_html("<style>p { color: #f00 }</style><p>a <em>b</em></p>");
    doc.pump(&mut m());
    // a tie goes to the page, which comes later
    assert_eq!(color_of(&doc, "p"), Color::rgb(0xff, 0, 0));
    assert_eq!(color_of(&doc, "em"), Color::rgb(0x0a, 0x0b, 0x0c));

    // a sheet added later reaches the live document, and outlives its
    // `load_html`
    crate::host::add_css("b { color: #111111 }");
    doc.load_html("<b>c</b>");
    doc.pump(&mut m());
    assert_eq!(color_of(&doc, "b"), Color::rgb(0x11, 0x11, 0x11));
}

#[test]
fn host_behaviors_attach_by_name_and_by_selector() {
    use crate::behavior::{Behavior, BehaviorCtx};
    use std::cell::RefCell;

    #[derive(Clone, Default)]
    struct Log(Rc<RefCell<Vec<String>>>);
    struct Named(Log, &'static str);
    impl Behavior for Named {
        fn attached(&mut self, _: NodeId, _: &mut BehaviorCtx<'_>) {
            self.0.0.borrow_mut().push(self.1.to_string());
        }
    }

    let log = Log::default();
    let l = log.clone();
    crate::host::register_behavior("lamp", move |_| Named(l.clone(), "host lamp"));
    let mut doc = Document::new();
    doc.load_html("<div id=a style='behavior: lamp'></div><p class=x></p>");
    doc.pump(&mut m());
    assert_eq!(*log.0.borrow(), ["host lamp"]);

    // a rule registered after the page loaded attaches on the next pump
    let l = log.clone();
    crate::host::attach_behavior("p.x", move |_| Named(l.clone(), "host rule")).unwrap();
    doc.pump(&mut m());
    assert_eq!(*log.0.borrow(), ["host lamp", "host rule"]);
    let p = doc.query("p").unwrap();
    assert_eq!(doc.behaviors_of(p), ["@p.x"]);
    assert!(crate::host::attach_behavior("p[", |_| Named(Log::default(), "")).is_err());

    // a document's own registration of the name wins there
    let mut own = Document::new();
    let l = log.clone();
    own.register_behavior("lamp", move |_| Named(l.clone(), "own lamp"));
    own.load_html("<div style='behavior: lamp'></div>");
    own.pump(&mut m());
    assert_eq!(log.0.borrow().last().unwrap(), "own lamp");
}

#[test]
fn built_in_behaviors_come_from_the_host() {
    let mut doc = Document::new();
    doc.load_html("<input type=checkbox id=c>");
    doc.pump(&mut m());
    let c = doc.query("#c").unwrap();
    assert_eq!(doc.behaviors_of(c), ["checkbox"]);
}

#[cfg(feature = "script")]
#[test]
fn a_host_function_reaches_every_runtime_and_a_documents_own_wins() {
    let mut early = Document::new();
    early.eval_script("1").unwrap(); // its runtime runs before the function exists
    let calls = Rc::new(Cell::new(0));
    let c = calls.clone();
    crate::host::expose("app.twice", move |_, args| {
        c.set(c.get() + 1);
        Ok(Value::Float(args[0].as_f64().unwrap_or(0.0) * 2.0))
    })
    .unwrap();
    assert!(crate::host::expose("app.bad-name", |_, _| Ok(Value::Undefined)).is_err());
    assert_eq!(early.eval_script("app.twice(2)").unwrap(), "4");

    // a runtime that starts later has it from the start
    let mut late = Document::new();
    assert_eq!(late.eval_script("app.twice(5)").unwrap(), "10");
    assert_eq!(calls.get(), 2);

    // Local Rust registrations survive a new JS realm without affecting peers.
    late.expose("app.twice", |_, _| Ok(Value::string("own")))
        .unwrap();
    assert_eq!(early.eval_script("app.twice(1)").unwrap(), "2");
    crate::host::expose("app.twice", |_, _| Ok(Value::string("host again"))).unwrap();
    late.pump(&mut m());
    assert_eq!(late.eval_script("app.twice(1)").unwrap(), "\"own\"");
    late.load_html("<p>new page</p>");
    assert_eq!(late.eval_script("app.twice(1)").unwrap(), "\"own\"");
    assert_eq!(early.eval_script("app.twice(1)").unwrap(), "\"host again\"");
}

#[test]
fn documents_share_the_hosts_clipboard() {
    let mut one = Document::new();
    let mut two = Document::new();
    one.with_clipboard(|c| c.set_text("copied in one").unwrap());
    assert_eq!(
        two.with_clipboard(|c| c.text().unwrap()).as_deref(),
        Some("copied in one")
    );
    // the application's own, for every document at once
    crate::host::set_clipboard(rwg_clipboard::MemoryClipboard::default());
    assert_eq!(one.with_clipboard(|c| c.text().unwrap()), None);
}

/// A CSS function where a size is expected may return a size keyword as a
/// string (ADR-0217): `size: saved(width) saved(height)` is a saved length,
/// or `fit-content` when there's none.
#[test]
fn a_css_function_may_size_with_fit_content() {
    struct Saved(Option<f32>);
    impl CssFunction for Saved {
        fn evaluate(
            &self,
            _: &CssFunctionCall,
            _: &mut CssEvaluator<'_>,
            _: CssExpectedType,
            _: &CssEvalContext,
        ) -> Result<Value, CssFunctionError> {
            Ok(match self.0 {
                Some(px) => Value::dip(px),
                None => Value::string("fit-content"),
            })
        }
    }
    let size_of = |saved: Option<f32>| {
        let mut doc = Document::new();
        doc.register_css_function("saved", Saved(saved)).unwrap();
        doc.load_html("<style>html { size: saved(width) saved(height) }</style><p>x</p>");
        doc.pump(&mut m());
        let html = doc.query("html").unwrap();
        let s = doc.computed_style(html).unwrap();
        (s.width, s.height)
    };
    use rwg_css::values::LengthValue::{Dip, FitContent};
    assert_eq!(size_of(None), (FitContent, FitContent));
    assert_eq!(size_of(Some(420.0)), (Dip(420.0), Dip(420.0)));

    // in `size`, an array of two sizes is both axes; alone in `width`, it
    // means nothing
    struct Both;
    impl CssFunction for Both {
        fn evaluate(
            &self,
            _: &CssFunctionCall,
            _: &mut CssEvaluator<'_>,
            _: CssExpectedType,
            _: &CssEvalContext,
        ) -> Result<Value, CssFunctionError> {
            Ok(Value::Array(vec![
                Value::dip(300.0),
                Value::string("fit-content"),
            ]))
        }
    }
    let mut doc = Document::new();
    doc.register_css_function("both", Both).unwrap();
    doc.load_html("<style>html { size: both() } body { width: both() }</style><p>x</p>");
    doc.pump(&mut m());
    let html = doc.computed_style(doc.query("html").unwrap()).unwrap();
    assert_eq!((html.width, html.height), (Dip(300.0), FitContent));
    let body = doc.computed_style(doc.query("body").unwrap()).unwrap();
    assert_eq!(body.width, rwg_css::values::LengthValue::Auto);
}
