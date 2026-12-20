use rwg::events::{Modifiers, MouseButton};
use rwg::{Document, Point, Size, Url};
use rwg_example_external_assets::{MAIN, OTHER};
use std::time::{Duration, Instant};

fn ready(doc: &mut Document) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        doc.pump(&mut rwg::CrudeText);
        if doc.is_ready() {
            break;
        }
        assert!(Instant::now() < end, "external resources did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    doc.pump(&mut rwg::CrudeText);
}

#[test]
fn two_html_pages_use_the_same_files_and_keep_independent_component_state() {
    rwg_example_external_assets::install();
    let mut docs = [Document::new(), Document::new()];
    for (doc, html) in docs.iter_mut().zip([MAIN, OTHER]) {
        doc.set_viewport(Size::new(660.0, 440.0));
        doc.load_html_with_base(html, Url::parse("app:///pages/main.html").unwrap());
        ready(doc);
        assert_eq!(
            doc.dom().text_content(doc.query("#status").unwrap()),
            "External JS and CSS ready"
        );
        assert_eq!(doc.dom().text_content(doc.query(".count").unwrap()), "0");
    }
    // Use actual pointer input, including a second click after rerendering.
    // Updating the component directly would miss a broken event binding.
    for expected in ["1", "2"] {
        let node = docs[0].query("button.increment").unwrap();
        let bounds = docs[0].box_of(node).unwrap();
        let pt = Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
        docs[0].pointer_down(pt, MouseButton::Left, Modifiers::default());
        docs[0].pointer_up(pt, MouseButton::Left, Modifiers::default());
        docs[0].pump(&mut rwg::CrudeText);
        assert_eq!(
            docs[0].dom().text_content(docs[0].query(".count").unwrap()),
            expected
        );
    }
    assert_eq!(
        docs[1].dom().text_content(docs[1].query(".count").unwrap()),
        "0"
    );
}

#[test]
fn lifecycle_page_keeps_rust_and_js_vetoes_independent() {
    rwg_example_external_assets::install();
    let window = rwg_example_external_assets::open_lifecycle();
    window
        .with_document(|doc| {
            doc.set_viewport(Size::new(680.0, 480.0));
            ready(doc);
        })
        .unwrap();
    window.request_close();
    assert!(window.is_open());
    for (selector, stays_open) in [("#rust-veto", true), ("#js-veto", false)] {
        window
            .with_document(|doc| {
                let bounds = doc.box_of(doc.query(selector).unwrap()).unwrap();
                let pt = Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
                doc.pointer_down(pt, MouseButton::Left, Modifiers::default());
                doc.pointer_up(pt, MouseButton::Left, Modifiers::default());
                doc.pump(&mut rwg::CrudeText);
            })
            .unwrap();
        window.request_close();
        assert_eq!(window.is_open(), stays_open);
    }
}

#[test]
fn module_component_handles_clicks_and_restarts_with_the_page() {
    rwg_example_external_assets::install();
    let mut doc = Document::new();
    doc.set_viewport(Size::new(660.0, 440.0));
    for _ in 0..3 {
        doc.load_html_with_base(
            rwg_example_external_assets::MODULES,
            Url::parse("app:///pages/modules.html").unwrap(),
        );
        ready(&mut doc);
        assert_eq!(
            doc.dom().text_content(doc.query(".value").unwrap()),
            "Clicked 0 times"
        );
        let bounds = doc.box_of(doc.query("button").unwrap()).unwrap();
        let pt = Point::new(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0);
        doc.pointer_down(pt, MouseButton::Left, Modifiers::default());
        doc.pointer_up(pt, MouseButton::Left, Modifiers::default());
        doc.pump(&mut rwg::CrudeText);
        assert_eq!(
            doc.dom().text_content(doc.query(".value").unwrap()),
            "Clicked 1 time"
        );
        assert!(
            doc.dom()
                .text_content(doc.query("#status").unwrap())
                .contains("app:///modules/main.js")
        );
        assert!(doc.component_failures().is_empty());
    }
}

#[test]
#[ignore = "writes a rendered verification artifact"]
fn render_loaded_external_component() {
    render_page(MAIN, "external-assets-snapshot.png");
}

#[test]
#[ignore = "writes a rendered verification artifact"]
fn render_loaded_static_modules() {
    render_page(
        rwg_example_external_assets::MODULES,
        "static-modules-snapshot.png",
    );
}

fn render_page(html: &str, filename: &str) {
    rwg_example_external_assets::install();
    let mut doc = Document::new();
    let size = Size::new(660.0, 440.0);
    doc.set_viewport(size);
    doc.load_html_with_base(html, Url::parse("app:///pages/main.html").unwrap());
    ready(&mut doc);
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    for _ in 0..3 {
        doc.pump(text.as_mut());
    }
    #[cfg(windows)]
    let shot = rwg::win::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(target_os = "macos")]
    let shot = rwg::mac::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(target_os = "linux")]
    let shot = rwg::linux::snapshot(&doc, size, 1.0).unwrap();
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/shots")
            .join(filename);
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
}
