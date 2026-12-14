//! `RWG_TRACE_HOVER`'s diagnostics routing (part of the whole-`rwg`
//! diagnostics migration) has to run in a dedicated process: `trace_hover()`
//! latches its answer in a `OnceLock` the very first time anything calls it,
//! and every other pointer-event test in the crate's own `--lib` binary calls
//! `pointer_moved`/`hit`/etc. too -- whichever test happens to run first
//! (they're parallel by default) would freeze the flag to `false` before this
//! test ever got a chance to set the env var. A `tests/*.rs` file compiles to
//! its own separate binary, so as long as this file has exactly one `#[test]`
//! (nothing else in-process to race with), setting the env var as the very
//! first statement reliably wins.

use rwg_diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticSink, Diagnostics};
use rwg_engine::events::Modifiers;
use rwg_engine::{CrudeText, Document};
use rwg_geom::{Point, Size};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recording(Mutex<Vec<Diagnostic>>);

impl DiagnosticSink for Recording {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}

#[test]
fn hover_hit_testing_reports_through_diagnostics_when_trace_hover_is_set() {
    // SAFETY: whole-process env state, but this binary has exactly one test.
    unsafe { std::env::set_var("RWG_TRACE_HOVER", "1") };

    let mut d = Document::new();
    d.set_viewport(Size::new(200.0, 200.0));
    d.load_html("<div id=a style='width:50px;height:50px'></div>");

    let sink = Arc::new(Recording::default());
    let diagnostics: Diagnostics = d.diagnostics();
    diagnostics.set_sink(sink.clone());

    d.pump(&mut CrudeText);
    d.pointer_moved(Point::new(10.0, 10.0), Modifiers::default(), 0);
    d.pump(&mut CrudeText);

    let recorded = sink.0.lock().unwrap();
    assert!(
        !recorded.is_empty(),
        "RWG_TRACE_HOVER=1 must produce at least one diagnostic"
    );
    assert!(
        recorded
            .iter()
            .all(|d| d.target == "engine.hover" && d.level == DiagnosticLevel::Trace)
    );
    assert!(
        recorded.iter().any(|d| d.message.contains("pointer_moved")),
        "expected a pointer_moved trace line, got: {recorded:#?}"
    );
}
