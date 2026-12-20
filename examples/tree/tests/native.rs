use rwg::{
    CrudeText, Diagnostic, DiagnosticLevel, DiagnosticSink, Document, Size,
    tree::{
        TreeHandle,
        source::{ItemId, NavigationStatus},
    },
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Recorder(Mutex<Vec<Diagnostic>>);
impl DiagnosticSink for Recorder {
    fn emit(&self, d: &Diagnostic) {
        self.0.lock().unwrap().push(d.clone());
    }
}
fn until(doc: &mut Document, mut done: impl FnMut(&Document) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        doc.pump(&mut CrudeText);
        if done(doc) {
            return;
        }
        assert!(Instant::now() < deadline, "tree source did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn ready(script: bool) -> (Document, TreeHandle, Arc<Recorder>) {
    let mut doc = Document::new();
    let recorder = Arc::new(Recorder::default());
    doc.diagnostics().set_sink(recorder.clone());
    doc.set_viewport(Size::new(900.0, 620.0));
    #[cfg(feature = "script")]
    let page = if script {
        rwg_example_tree::SCRIPT_PAGE
    } else {
        rwg_example_tree::PAGE
    };
    #[cfg(not(feature = "script"))]
    let page = {
        assert!(!script);
        rwg_example_tree::PAGE
    };
    doc.load_html(page);
    if !script {
        rwg_example_tree::setup(&mut doc);
    }
    until(&mut doc, |d| !d.query_all("#files li").is_empty());
    let tree = doc.tree_handle(doc.query("#files").unwrap()).unwrap();
    (doc, tree, recorder)
}
fn clean(recorder: &Recorder) {
    let entries = recorder.0.lock().unwrap();
    assert!(
        !entries.iter().any(|d| d.level >= DiagnosticLevel::Warn),
        "{entries:?}"
    );
}
fn exercise(script: bool) {
    let (mut doc, tree, recorder) = ready(script);
    assert!(doc.query_all("#files li").len() < 100);
    let op = tree.reveal(&mut doc, ItemId(1_000_001_000)).unwrap();
    until(&mut doc, |_| op.status() != NavigationStatus::Pending);
    assert_eq!(op.status(), NavigationStatus::Found(ItemId(1_000_001_000)));
    let file = tree.item_node(&doc, ItemId(1_000_001_000)).unwrap();
    assert_eq!(doc.dom().get_attribute(file, "aria-level"), Some("2"));
    assert!(doc.query_all("#files li").len() < 100);
    let a11y = doc.accessibility_tree(1.0);
    assert!(
        a11y.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("File 1000.rs"))
    );
    clean(&recorder);
}
#[test]
fn worker_reveals_a_file_beyond_a_million_logical_items() {
    exercise(false);
}
#[cfg(feature = "script")]
#[test]
fn js_uses_the_same_native_projection_and_accessibility() {
    exercise(true);
}

#[test]
#[ignore = "writes a real-render PNG for visual review"]
fn render_snapshot() {
    let (mut doc, tree, recorder) = ready(false);
    tree.set_item_expanded(&mut doc, ItemId(1), true).unwrap();
    until(&mut doc, |d| tree.item_node(d, ItemId(1_000_001)).is_some());
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    doc.set_viewport(Size::new(899.0, 620.0));
    doc.pump(text.as_mut());
    doc.set_viewport(Size::new(900.0, 620.0));
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    let authored = doc.query("#static").unwrap();
    let tests = doc.query("#static li[key=tests]").unwrap();
    doc.tree_handle(authored)
        .unwrap()
        .set_expanded(&mut doc, tests, true)
        .unwrap();
    for (preset, file) in [
        ("explorer", "native-tree.png"),
        ("classic", "native-tree-branches.png"),
        ("editor", "native-tree-guides.png"),
    ] {
        for root in [authored, tree.node()] {
            doc.set_attribute(root, "class", preset);
        }
        // Make guide rails visible without redirecting the desktop pointer.
        let port = doc.viewport_rect_of(authored).unwrap();
        doc.pointer_moved(
            rwg::Point::new(port.x + 5.0, port.y + 5.0),
            Default::default(),
            0,
        );
        for _ in 0..4 {
            doc.pump(text.as_mut());
        }
        #[cfg(windows)]
        let shot = rwg::win::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
        #[cfg(target_os = "macos")]
        let shot = rwg::mac::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
        #[cfg(target_os = "linux")]
        let shot = rwg::linux::snapshot(&doc, Size::new(900.0, 620.0), 1.0).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/shots")
            .join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::save_buffer(
            path,
            &shot.rgba,
            shot.width,
            shot.height,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    clean(&recorder);
}

#[test]
#[ignore = "profiles real text layout during animated mouse wheel scrolling"]
fn mouse_wheel_profile() {
    let (mut doc, _, recorder) = ready(false);
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    doc.set_viewport(Size::new(899.0, 620.0));
    doc.pump(text.as_mut());
    doc.set_viewport(Size::new(900.0, 620.0));
    for _ in 0..4 {
        doc.pump(text.as_mut());
    }
    let root = doc.query("#files").unwrap();
    let rect = doc.box_of(root).unwrap();
    let pos = rwg::Point::new(rect.x + 100.0, rect.y + 50.0);
    doc.pointer_moved(pos, Default::default(), 0);
    doc.set_animation_time(0.0);
    doc.pump(text.as_mut());
    let mut times = vec![];
    let mut restyle = Duration::ZERO;
    let mut layout = Duration::ZERO;
    let mut paint = Duration::ZERO;
    for frame in 0..120 {
        let started = Instant::now();
        doc.set_animation_time(frame as f64 * 1000.0 / 60.0);
        if frame % 8 == 0 {
            doc.wheel_notched(pos, 0.0, 48.0, Default::default());
        }
        let stats = doc.pump_timed(text.as_mut());
        times.push(started.elapsed());
        restyle += stats.restyle;
        layout += stats.layout;
        paint += stats.paint;
    }
    times.sort_unstable();
    println!(
        "wheel: median={:?} p95={:?} max={:?} restyle={restyle:?} layout={layout:?} paint={paint:?} offset={} rows={} diagnostics={:?}",
        times[60],
        times[114],
        times[119],
        doc.scroll_offset(root).y,
        doc.query_all("#files li").len(),
        recorder.0.lock().unwrap()
    );
    assert!(
        doc.scroll_offset(root).y > 600.0,
        "wheel animation did not advance"
    );
}
