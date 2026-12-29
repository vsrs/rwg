//! Resource completion order is controlled independently of DOM order.
#[cfg(feature = "script")]
#[path = "es_modules.rs"]
mod es_modules;

use super::*;
use rwg_resources::{ErrorCode, LoadError, Response, SchemeHandler};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Gate {
    open: Mutex<bool>,
    cv: Condvar,
}
impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(false),
            cv: Condvar::new(),
        })
    }
    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.cv.notify_all();
    }
}
struct Release(Arc<Gate>);
impl Drop for Release {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[derive(Clone)]
struct Assets {
    files: Arc<HashMap<String, Vec<u8>>>,
    counts: Arc<Mutex<HashMap<String, usize>>>,
    held: Option<(String, Arc<Gate>)>,
}
impl Assets {
    fn new(files: &[(&str, &str)]) -> Self {
        Self {
            files: Arc::new(
                files
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                    .collect(),
            ),
            counts: Default::default(),
            held: None,
        }
    }
    fn count(&self, url: &str) -> usize {
        *self.counts.lock().unwrap().get(url).unwrap_or(&0)
    }
}
impl SchemeHandler for Assets {
    fn schemes(&self) -> &[&str] {
        &["app"]
    }
    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        *self
            .counts
            .lock()
            .unwrap()
            .entry(url.to_string())
            .or_default() += 1;
        if let Some((held, gate)) = &self.held
            && held == url.as_str()
        {
            let mut open = gate.open.lock().unwrap();
            while !*open {
                open = gate.cv.wait(open).unwrap();
            }
        }
        self.files
            .get(url.as_str())
            .cloned()
            .map(|b| Response::new(b, None))
            .ok_or_else(|| LoadError {
                code: ErrorCode::NotFound,
                message: url.to_string(),
            })
    }
}
fn until(doc: &mut Document, mut done: impl FnMut(&Document) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        doc.pump(&mut m());
        if done(doc) {
            break;
        }
        assert!(Instant::now() < end, "asset load did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn load(doc: &mut Document, html: &str) {
    doc.load_html_with_base(html, Url::parse("app:///pages/main.html").unwrap());
}
fn color(doc: &Document) -> rwg_value::Color {
    doc.computed_style(doc.query("#x").unwrap()).unwrap().color
}

#[test]
fn external_css_imports_preserve_order_media_and_parent_url() {
    let assets = Assets::new(&[
        (
            "app:///pages/css/main.css",
            "@import 'nested/theme.css' (min-width: 500px); #x { color: red; background-image: url('../pic.png'); }",
        ),
        (
            "app:///pages/css/nested/theme.css",
            "#x { color: green; width: 91px; --picture: url('../../other.png'); }",
        ),
        ("app:///pages/last.css", "#x { color: blue; }"),
    ]);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    doc.set_viewport(Size::new(700.0, 300.0));
    load(
        &mut doc,
        "<style>#x { color: black; }</style><link rel=stylesheet href=css/main.css><link rel=stylesheet href=last.css><div id=x>X</div>",
    );
    assert!(!doc.is_ready());
    until(&mut doc, Document::is_ready);
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
    let sheet = doc.inner.borrow();
    let s = sheet.styles.get(&doc.query("#x").unwrap()).unwrap();
    assert!(format!("{s:?}").contains("app:///pages/pic.png"));
    drop(sheet);
    assert_eq!(doc.box_of(doc.query("#x").unwrap()).unwrap().w, 91.0);
    doc.set_viewport(Size::new(300.0, 300.0));
    doc.pump(&mut m());
    assert_ne!(doc.box_of(doc.query("#x").unwrap()).unwrap().w, 91.0);
    assert_eq!(assets.count("app:///pages/css/nested/theme.css"), 1);
}

#[test]
fn later_inline_css_wins_even_when_external_css_finishes_last() {
    crate::host::register_scheme(Assets::new(&[("app:///pages/a.css", "#x { color: red; }")]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<link rel=stylesheet href=a.css><style>#x { color: blue; }</style><p id=x>X</p>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn a_sheet_waits_for_imports_before_applying_parent_rules() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[
        (
            "app:///pages/a.css",
            "@import 'palette.css'; #x { color: var(--ink); }",
        ),
        ("app:///pages/palette.css", ":root { --ink: blue; }"),
    ]);
    assets.held = Some(("app:///pages/palette.css".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<style>#x { color: red; }</style><link rel=stylesheet href=a.css><p id=x>X</p>",
    );
    until(&mut doc, |_| assets.count("app:///pages/palette.css") == 1);
    assert!(!doc.is_ready());
    assert_eq!(color(&doc), rwg_value::Color::rgb(255, 0, 0));
    gate.release();
    until(&mut doc, Document::is_ready);
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn inline_styles_apply_while_a_later_external_root_is_pending() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[("app:///pages/slow.css", "#x { color: blue; }")]);
    assets.held = Some(("app:///pages/slow.css".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<style>#x { color: red; }</style><link rel=stylesheet href=slow.css><p id=x>X</p>",
    );
    until(&mut doc, |_| assets.count("app:///pages/slow.css") == 1);
    assert_eq!(color(&doc), rwg_value::Color::rgb(255, 0, 0));
    gate.release();
    until(&mut doc, Document::is_ready);
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn typed_readiness_listener_works_without_a_script_runtime() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[("app:///pages/slow.css", "#x { color: blue; }")]);
    assets.held = Some(("app:///pages/slow.css".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(&mut doc, "<link rel=stylesheet href=slow.css><p id=x>X</p>");
    let count = Rc::new(Cell::new(0));
    let notifications = count.clone();
    let root = doc.dom().document();
    doc.on(root, EventKind::DomContentLoaded, move |_, event| {
        assert!(event.is(EventKind::DomContentLoaded));
        assert!(!event.cancelable);
        notifications.set(notifications.get() + 1);
    });
    until(&mut doc, |_| assets.count("app:///pages/slow.css") == 1);
    assert_eq!(count.get(), 0);
    gate.release();
    until(&mut doc, Document::is_ready);
    doc.pump(&mut m());
    assert_eq!(count.get(), 1);
}

#[test]
#[cfg(feature = "script")]
fn lifecycle_ready_is_posted_after_components_and_native_hooks_precede_js() {
    use crate::window::Window;
    let log = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = log.clone();
    let parsed = log.clone();
    let ready = log.clone();
    let complete = log.clone();
    let setup = log.clone();
    let w = Window::builder()
        .expose("record", move |_, args| {
            record.borrow_mut().push(args[0].to_string());
            Ok(rwg_value::Value::Undefined)
        })
        .on_event(EventKind::DocumentParsed, move |_, _| parsed.borrow_mut().push("rust parsed".into()))
        .on_event(EventKind::DomContentLoaded, move |_, _| ready.borrow_mut().push("rust ready".into()))
        .on_event(EventKind::DocumentComplete, move |_, _| complete.borrow_mut().push("rust complete".into()))
        .on_ready(move |_, _| setup.borrow_mut().push("rust setup".into()))
        .html("<style>lifecycle-card { display:block; }</style><script>record('script'); class LifecycleCard extends Element { render() { return <div id={'mounted'}>Mounted</div>; } } window.on('ready',()=>record('js window capture'),true); document.on('document-ready',()=>{record('js ready '+document.readyState+' '+(document.querySelector('#mounted').getBoundingClientRect().width>0));}); document.on('document-complete',()=>record('js complete '+document.readyState)); function unused(){record('removed');} document.on('ready',unused); document.removeEventListener('DOMContentLoaded',unused);</script><lifecycle-card></lifecycle-card>")
        .open();
    assert_eq!(&*log.borrow(), &["rust parsed", "script", "rust setup"]);
    w.with_document(|doc| {
        doc.content_size(&mut m(), Size::new(1000.0, 800.0));
        assert_eq!(&*log.borrow(), &["rust parsed", "script", "rust setup"]);
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.pump(&mut m());
        doc.pump(&mut m());
    })
    .unwrap();
    assert_eq!(
        &*log.borrow(),
        &[
            "rust parsed",
            "script",
            "rust setup",
            "rust ready",
            "js window capture",
            "js ready interactive true",
            "rust complete",
            "js complete complete"
        ]
    );
    w.close();
}

#[test]
#[cfg(feature = "script")]
fn lifecycle_listener_mutations_are_painted_before_the_host_goes_idle() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(r#"
        <style>ready-panel { display:block; } .hidden { display:none; }</style>
        <ready-panel id="panel"></ready-panel><p id="complete" class="hidden">Complete</p>
        <script>
          globalThis.stages = [];
          class ReadyPanel extends Element {
            render() { return this.ready ? <textarea id="editor">Ready</textarea> : <div id="initial">Initial</div>; }
          }
          document.on('DOMContentLoaded', () => {
            stages.push(document.querySelector('#initial').getBoundingClientRect().width > 0);
            document.querySelector('#panel').componentUpdate({ready:true});
          });
          document.on('complete', () => {
            stages.push('complete');
            document.querySelector('#complete').classList.remove('hidden');
          });
        </script>
    "#);
    // A native host presents this result and sleeps without additional input.
    let changed = doc.pump(&mut m());
    let editor = doc
        .query("#editor")
        .expect("The ready listener rendered its component");
    assert!(
        doc.box_of(editor).is_some_and(|b| b.h > 0.0),
        "The first presented frame must contain the editor"
    );
    let complete = doc.query("#complete").unwrap();
    assert!(
        doc.box_of(complete).is_some_and(|b| b.h > 0.0),
        "Complete listener mutations must be presented too"
    );
    assert!(changed);
    assert!(
        !doc.needs_pump(),
        "No listener mutation is stranded after the frame"
    );
    assert_eq!(
        js(&mut doc, "JSON.stringify(stages)"),
        "\"[true,\\\"complete\\\"]\""
    );
}

#[test]
#[cfg(feature = "script")]
fn script_dom_image_events_follow_the_current_source() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[]);
    let mut png = Vec::new();
    image::DynamicImage::new_rgba8(7, 5)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    Arc::make_mut(&mut assets.files).insert("app:///pages/test.png".into(), png);
    assets.held = Some(("app:///pages/slow".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        r#"<img src=slow style="width:60px;height:40px">
        <script>
        const pic=$('img'), seen=[];
        pic.on('load', e => seen.push([e.type,pic.complete,pic.naturalWidth,pic.naturalHeight]));
        pic.on('error', e => seen.push([e.type,pic.complete,pic.naturalWidth]));
        document.on('load', () => seen.push('bubbled'));
        </script>"#,
    );
    until(&mut doc, |d| {
        d.is_ready() && assets.count("app:///pages/slow") == 1
    });
    assert_eq!(
        js(&mut doc, "[document.baseURI,pic.complete,pic.naturalWidth]"),
        r#"["app:///pages/main.html",false,0]"#
    );
    js(&mut doc, "pic.src='test.png'");
    until(&mut doc, |d| d.inner.borrow().pending_images.is_empty());
    gate.release();
    until(&mut doc, |d| {
        d.inner.borrow().lifecycle.phase == lifecycle::Phase::Complete
    });
    assert_eq!(
        js(&mut doc, "[pic.src,pic.currentSrc,seen]"),
        r#"["app:///pages/test.png","app:///pages/test.png",[["load",true,7,5]]]"#
    );
    js(&mut doc, "pic.src='missing'");
    until(&mut doc, |d| d.inner.borrow().pending_images.is_empty());
    js(&mut doc, "pic.src='test.png'");
    doc.pump(&mut m());
    assert_eq!(
        js(&mut doc, "seen"),
        r#"[["load",true,7,5],["error",true,0],["load",true,7,5]]"#
    );
    assert_eq!(assets.count("app:///pages/test.png"), 1);
}

#[test]
#[cfg(feature = "script")]
fn complete_waits_for_hidden_images_and_for_failures_without_repeating() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[]);
    assets.held = Some(("app:///pages/hidden.png".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script>globalThis.stages=[]; document.on('ready',()=>stages.push('ready:'+document.readyState)); document.on('complete',()=>stages.push('complete:'+document.readyState));</script><img style='display:none' src=hidden.png>",
    );
    until(&mut doc, |_| assets.count("app:///pages/hidden.png") == 1);
    assert_eq!(js(&mut doc, "stages.join(',')"), "\"ready:interactive\"");
    gate.release();
    until(&mut doc, |d| {
        d.inner.borrow().lifecycle.phase == lifecycle::Phase::Complete
    });
    assert_eq!(
        js(&mut doc, "stages.join(',')"),
        "\"ready:interactive,complete:complete\""
    );
    for _ in 0..3 {
        doc.pump(&mut m());
    }
    assert_eq!(js(&mut doc, "stages.length"), "2");
}

#[test]
fn lifecycle_pending_resources_are_per_document_and_release_on_replacement() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[]);
    assets.held = Some(("app:///pages/slow.png".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut one = Document::new();
    let mut two = Document::new();
    let mut unrelated = Document::new();
    let html = "<img style='display:none' src=slow.png>";
    load(&mut one, html);
    load(&mut two, html);
    load(&mut unrelated, "<p>Ready</p>");
    unrelated.pump(&mut m());
    assert!(unrelated.inner.borrow().lifecycle.phase == lifecycle::Phase::Complete);
    let one_id = one.inner.borrow().doc_id;
    let two_id = two.inner.borrow().doc_id;
    assert_eq!(crate::host::pending_resources(one_id), 1);
    assert_eq!(crate::host::pending_resources(two_id), 1);
    load(&mut one, "<p>Replacement</p>");
    one.pump(&mut m());
    assert_eq!(crate::host::pending_resources(one_id), 0);
    assert_eq!(crate::host::pending_resources(two_id), 1);
    gate.release();
    until(&mut two, |d| {
        d.inner.borrow().lifecycle.phase == lifecycle::Phase::Complete
    });
    assert_eq!(crate::host::pending_resources(two_id), 0);
    assert_eq!(assets.count("app:///pages/slow.png"), 1);
}

#[test]
#[cfg(feature = "script")]
fn reload_veto_and_final_notifications_preserve_then_replace_the_page() {
    let stages = Rc::new(RefCell::new(Vec::new()));
    let recorded = stages.clone();
    crate::host::expose("recordStage", move |_, args| {
        recorded.borrow_mut().push(args[0].to_string());
        Ok(rwg_value::Value::Undefined)
    })
    .unwrap();
    let mut doc = Document::new();
    load(
        &mut doc,
        "<p id=old>Old</p><script>globalThis.veto=true; document.on('closerequest',e=>{recordStage('request:'+e.reason); if(veto)e.preventDefault();}); document.on('document-unload',e=>recordStage('unload:'+e.reason+':'+!!document.querySelector('#old'))); document.on('ready',()=>recordStage('old ready'));</script>",
    );
    doc.pump(&mut m());
    assert!(!doc.request_load_html("<p id=new>New</p>"));
    assert!(doc.query("#old").is_some());
    js(&mut doc, "veto=false");
    assert!(doc.request_load_html("<p id=new>New</p><script>recordStage('new script'); document.on('ready',()=>recordStage('new ready'));</script>"));
    doc.pump(&mut m());
    assert_eq!(
        stages.borrow().join(","),
        "old ready,request:2,request:2,unload:2:true,new script,new ready"
    );
    assert!(doc.query("#new").is_some());
}

#[test]
fn import_cycles_and_missing_files_settle_and_keep_parent_rules() {
    crate::host::register_scheme(Assets::new(&[
        (
            "app:///pages/a.css",
            "@import 'b.css'; @import 'missing.css'; #x { color: red; }",
        ),
        ("app:///pages/b.css", "@import 'a.css'; #x { color: blue; }"),
    ]));
    let mut doc = Document::new();
    load(&mut doc, "<link rel=stylesheet href=a.css><p id=x>X</p>");
    until(&mut doc, Document::is_ready);
    assert_eq!(color(&doc), rwg_value::Color::rgb(255, 0, 0));
}

#[test]
fn inline_pages_are_synchronous_and_external_graph_is_optional() {
    let mut doc = Document::new();
    doc.load_html("<style>#x { color: blue; }</style><p id=x>X</p>");
    assert!(doc.is_ready());
    assert!(doc.inner.borrow().external_styles.is_none());
    doc.pump(&mut m());
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn import_depth_and_expansion_limits_finish_without_fetching_beyond_limits() {
    let mut assets = Assets::new(&[]);
    let files = Arc::make_mut(&mut assets.files);
    for i in 0..40 {
        files.insert(
            format!("app:///pages/chain/{i}.css"),
            format!("@import '{}.css'; #x {{ color: red; }}", i + 1).into_bytes(),
        );
    }
    let imports = (0..300)
        .map(|i| format!("@import 'leaf/{i}.css';"))
        .collect::<String>();
    files.insert("app:///pages/wide.css".into(), imports.into_bytes());
    for i in 0..300 {
        files.insert(
            format!("app:///pages/leaf/{i}.css"),
            b"#x { color: blue; }".to_vec(),
        );
    }
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<link rel=stylesheet href=chain/0.css><p id=x>X</p>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(assets.count("app:///pages/chain/31.css"), 1);
    assert_eq!(assets.count("app:///pages/chain/32.css"), 0);
    load(&mut doc, "<link rel=stylesheet href=wide.css><p id=x>X</p>");
    until(&mut doc, Document::is_ready);
    assert_eq!(assets.count("app:///pages/leaf/254.css"), 1);
    assert_eq!(assets.count("app:///pages/leaf/255.css"), 0);
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[test]
fn html_and_external_css_images_use_different_relative_bases() {
    let mut assets = Assets::new(&[(
        "app:///pages/css/a.css",
        "#x { width: 20px; height: 20px; background-image: url('../bg.png'); }",
    )]);
    let rgba = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let files = Arc::make_mut(&mut assets.files);
    files.insert("app:///pages/bg.png".into(), png.clone());
    files.insert("app:///img.png?time=12:00".into(), png);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<link rel=stylesheet href=css/a.css><div id=x></div><img src='../img.png?time=12:00'>",
    );
    until(&mut doc, |d| {
        d.display_list()
            .cmds()
            .iter()
            .filter(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
            .count()
            == 2
    });
    assert_eq!(assets.count("app:///pages/bg.png"), 1);
    assert_eq!(assets.count("app:///img.png?time=12:00"), 1);
}

#[test]
#[cfg(feature = "script")]
fn utf8_failures_bom_and_script_exceptions_report_source_and_continue() {
    #[derive(Default)]
    struct Sink(Mutex<Vec<String>>);
    impl rwg_diagnostics::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
            self.0.lock().unwrap().push(d.message.clone());
        }
    }
    let sink = Arc::new(Sink::default());
    crate::host::set_diagnostics(sink.clone());
    let mut assets = Assets::new(&[
        ("app:///pages/bom.js", "\u{feff}globalThis.bomRead=true;"),
        ("app:///pages/throw.js", "throw Error('source marker');"),
    ]);
    Arc::make_mut(&mut assets.files).insert("app:///pages/bad.js".into(), vec![0xff]);
    crate::host::register_scheme(assets);
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script src=bad.js></script><script src=bom.js></script><script src=throw.js></script><script>globalThis.lastRan=true;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "[bomRead,lastRan]"), "[true,true]");
    let messages = sink.0.lock().unwrap();
    assert!(
        messages
            .iter()
            .any(|s| s.contains("app:///pages/bad.js") && s.contains("UTF-8"))
    );
    assert!(
        messages
            .iter()
            .any(|s| s.contains("app:///pages/throw.js") && s.contains("source marker"))
    );
}

#[test]
fn added_author_css_imports_follow_document_sheets() {
    crate::host::register_scheme(Assets::new(&[(
        "app:///pages/a.css",
        "#x { color: blue; }",
    )]));
    let mut doc = Document::new();
    load(&mut doc, "<style>#x { color: red; }</style><p id=x>X</p>");
    doc.add_author_css("@import 'a.css';");
    until(&mut doc, |d| {
        d.inner
            .borrow()
            .external_styles
            .as_ref()
            .is_some_and(|s| !s.pending)
    });
    assert_eq!(color(&doc), rwg_value::Color::rgb(0, 0, 255));
}

#[cfg(feature = "script")]
fn js(doc: &mut Document, code: &str) -> String {
    doc.eval_script(code).unwrap()
}

#[test]
#[cfg(feature = "script")]
fn ordered_scripts_wait_for_earlier_source_and_styles_readiness_once() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[
        ("app:///pages/first.js", "globalThis.order.push('first');"),
        ("app:///pages/second.js", "order.push('second');"),
        ("app:///pages/a.css", "#x { color: blue; }"),
    ]);
    assets.held = Some(("app:///pages/first.js".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script>globalThis.order=['inline']; globalThis.readyCount=0; document.on('DOMContentLoaded',()=>{ readyCount++; order.push(document.readyState); });</script><link rel=stylesheet href=a.css><script src=first.js>throw Error('fallback must not run')</script><script src=second.js></script><script>order.push('last');</script><p id=x>X</p>",
    );
    until(&mut doc, |_| assets.count("app:///pages/second.js") == 1);
    let native_ready_count = Rc::new(Cell::new(0));
    let native_count = native_ready_count.clone();
    let root = doc.dom().document();
    doc.on(root, EventKind::DomContentLoaded, move |_, event| {
        assert_eq!(event.kind(), Some(EventKind::DomContentLoaded));
        assert!(event.bubbles);
        assert!(!event.cancelable);
        native_count.set(native_count.get() + 1);
    });
    assert_eq!(js(&mut doc, "order.join(',')"), "\"inline\"");
    assert_eq!(js(&mut doc, "document.readyState"), "\"loading\"");
    assert!(!doc.is_ready());
    gate.release();
    until(&mut doc, Document::is_ready);
    assert_eq!(
        js(&mut doc, "order.join(',')"),
        "\"inline,first,second,last,interactive\""
    );
    for _ in 0..4 {
        doc.pump(&mut m());
    }
    assert_eq!(js(&mut doc, "readyCount"), "1");
    assert_eq!(native_ready_count.get(), 1);
}

#[test]
#[cfg(feature = "script")]
fn old_pending_script_never_executes_in_replacement_page() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[("app:///pages/old.js", "globalThis.oldRan=true;")]);
    assets.held = Some(("app:///pages/old.js".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(&mut doc, "<script src=old.js></script>");
    until(&mut doc, |_| assets.count("app:///pages/old.js") == 1);
    load(
        &mut doc,
        "<script>globalThis.newRan=true;</script><p>New</p>",
    );
    assert!(doc.is_ready());
    gate.release();
    let url = Url::parse("app:///pages/old.js").unwrap();
    until(&mut doc, |d| d.resource(&url).ready().is_some());
    assert_eq!(
        js(&mut doc, "[typeof oldRan,newRan]"),
        "[\"undefined\",true]"
    );
}

#[test]
#[cfg(feature = "script")]
fn cache_shares_bytes_but_scripts_execute_for_each_document() {
    let assets = Assets::new(&[(
        "app:///pages/shared.js",
        "globalThis.runs=(globalThis.runs||0)+1;",
    )]);
    crate::host::register_scheme(assets.clone());
    let mut one = Document::new();
    let mut two = Document::new();
    load(
        &mut one,
        "<script src=shared.js></script><script src=shared.js></script>",
    );
    load(&mut two, "<script src=shared.js></script>");
    until(&mut one, Document::is_ready);
    until(&mut two, Document::is_ready);
    assert_eq!(assets.count("app:///pages/shared.js"), 1);
    assert_eq!(js(&mut one, "runs"), "2");
    assert_eq!(js(&mut two, "runs"), "1");
}

#[test]
#[cfg(feature = "script")]
fn failed_script_and_inert_types_do_not_stop_later_scripts() {
    crate::host::register_scheme(Assets::new(&[]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script type=application/json>{ invalid JS }</script><script type=module>throw Error('module ran')</script><script src=missing.js>throw Error('fallback ran')</script><script>globalThis.ok=42;</script>",
    );
    until(&mut doc, Document::is_ready);
    assert_eq!(js(&mut doc, "ok"), "42");
}

#[test]
#[cfg(feature = "script")]
fn external_jsx_registers_component_before_following_inline_script() {
    crate::host::register_scheme(Assets::new(&[(
        "app:///pages/card.js",
        "class SharedCard extends Element { render() { return <span>Shared component</span>; } }",
    )]));
    let mut doc = Document::new();
    load(
        &mut doc,
        "<script src=card.js></script><script>globalThis.kind=typeof SharedCard;</script><shared-card></shared-card>",
    );
    until(&mut doc, Document::is_ready);
    doc.pump(&mut m());
    assert_eq!(js(&mut doc, "kind"), "\"function\"");
    assert!(
        doc.dom()
            .text_content(doc.query("shared-card").unwrap())
            .contains("Shared component")
    );
}

#[test]
#[cfg(feature = "script")]
fn earlier_stylesheet_blocks_script_and_late_old_css_is_cancelled() {
    let gate = Gate::new();
    let _release = Release(gate.clone());
    let mut assets = Assets::new(&[("app:///pages/slow.css", "#x { color: blue; }")]);
    assets.held = Some(("app:///pages/slow.css".to_string(), gate.clone()));
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(
        &mut doc,
        "<link rel=stylesheet href=slow.css><script>globalThis.blockedRan=true;</script><p id=x>X</p>",
    );
    until(&mut doc, |_| assets.count("app:///pages/slow.css") == 1);
    assert_eq!(js(&mut doc, "typeof blockedRan"), "\"undefined\"");
    load(&mut doc, "<style>#x { color: red; }</style><p id=x>New</p>");
    gate.release();
    let url = Url::parse("app:///pages/slow.css").unwrap();
    until(&mut doc, |d| d.resource(&url).ready().is_some());
    assert_eq!(color(&doc), rwg_value::Color::rgb(255, 0, 0));
    assert_eq!(js(&mut doc, "typeof blockedRan"), "\"undefined\"");
}

#[test]
#[cfg(not(feature = "script"))]
fn script_disabled_build_does_not_fetch_script_sources() {
    let assets = Assets::new(&[("app:///pages/unused.js", "throw Error('disabled');")]);
    crate::host::register_scheme(assets.clone());
    let mut doc = Document::new();
    load(&mut doc, "<script src=unused.js></script><p>X</p>");
    doc.pump(&mut m());
    assert!(doc.is_ready());
    assert_eq!(assets.count("app:///pages/unused.js"), 0);
}
