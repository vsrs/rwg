#[path = "../src/guide_assets.rs"]
mod guide_assets;
#[path = "../src/guide_background.rs"]
mod guide_background;
#[path = "../src/guide_bridge.rs"]
mod guide_bridge;
#[path = "../src/guide_control.rs"]
mod guide_control;
#[path = "../src/guide_parts.rs"]
mod guide_parts;

use rwg::events::EventKind;

use rwg::{Color, Document, Size};

fn settle(document: &mut Document) {
    for _ in 0..3 {
        document.pump(&mut rwg::CrudeText);
    }
}

#[test]
fn script_native_call_returns_data_and_explicit_errors() {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    guide_bridge::install(&mut document);
    document.load_html("<div id=service style='behavior:echo-service'></div>");
    settle(&mut document);
    assert_eq!(
        document
            .eval_script("document.querySelector('#service').echo(' hello ')")
            .unwrap(),
        "\"hello\""
    );
    assert_eq!(
        document
            .eval_script(
                "document.querySelector('#service').invoke('echo', ' hello ')"
            )
            .unwrap(),
        "\"hello\""
    );
    assert_eq!(
        document
            .eval_script(
                "(() => { try { document.querySelector('#service').echo(42) } \
                 catch (e) { return e.message } })()"
            )
            .unwrap(),
        "\"echo expects one string\""
    );
    assert_eq!(
        document
            .eval_script(
                "(() => { try { document.querySelector('#service').invoke('unknown') } \
                 catch (e) { return e.name } })()"
            )
            .unwrap(),
        "\"TypeError\""
    );
}

#[test]
fn background_job_updates_only_on_ui_pump_and_closed_remote_rejects() {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    document.load_html("<p id=status>Waiting</p>");
    settle(&mut document);
    // Joining is fine in this headless test, not in a live UI callback.
    guide_background::start(&document, "first\nsecond".into())
        .join()
        .unwrap();
    let node = document.query("#status").unwrap();
    assert_eq!(document.dom().text_content(node), "Waiting");
    settle(&mut document);
    assert_eq!(document.dom().text_content(node), "Lines: 2");
    let remote = document.remote();
    drop(document);
    assert!(!remote.is_alive());
    assert!(!remote.post(|_| panic!("closed document must not run work")));
}

#[test]
fn embedded_assets_resolve_and_unknown_assets_fail() {
    use rwg::resources::{AppAssets, AppSchemeHandler};
    use rwg::{SchemeHandler, Url};
    let asset = guide_assets::Assets.get("logo.png").unwrap();
    assert!(asset.bytes.starts_with(b"\x89PNG"));
    let handler = AppSchemeHandler::new(guide_assets::Assets);
    assert_eq!(
        handler
            .get(&Url::parse("app:///logo.png").unwrap())
            .unwrap(),
        asset
    );
    assert!(
        handler
            .get(&Url::parse("app:///missing.png").unwrap())
            .is_err()
    );
    guide_assets::register();
    let mut document = Document::new();
    document.set_viewport(Size::new(200.0, 100.0));
    document.load_html("<p>Assets configured</p>");
    settle(&mut document);
}

#[test]
fn behavior_keeps_instances_independent_and_respects_disabled() {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    guide_control::install(&mut document);
    document.load_html("<style>.counter {behavior:button press-counter}</style><button id=a class=counter>A</button><button id=b class=counter>B</button><p id=status>Waiting</p>");
    settle(&mut document);
    let a = document.query("#a").unwrap();
    let b = document.query("#b").unwrap();
    document.dispatch_dom_event(a, EventKind::Click);
    document.dispatch_dom_event(a, EventKind::Click);
    document.dispatch_dom_event(b, EventKind::Click);
    settle(&mut document);
    assert_eq!(document.dom().get_attribute(a, "data-count"), Some("2"));
    assert_eq!(document.dom().get_attribute(b, "data-count"), Some("1"));
    document.set_attribute(a, "disabled", "");
    document.dispatch_dom_event(a, EventKind::Click);
    settle(&mut document);
    assert_eq!(document.dom().get_attribute(a, "data-count"), Some("2"));
}

#[test]
fn virtual_part_styles_update_without_creating_dom_nodes() {
    let mut document = Document::new();
    document.set_viewport(Size::new(400.0, 200.0));
    guide_parts::install(&mut document);
    document.load_html("<style>#sample {behavior:native-swatch; width:80px; height:40px} #sample swatch {background-color:red} #sample.active swatch {background-color:blue}</style><div id=sample></div>");
    settle(&mut document);
    let node = document.query("#sample").unwrap();
    assert_eq!(
        document
            .virtual_style(node, "swatch", &[])
            .unwrap()
            .background_color,
        Color::rgb(255, 0, 0)
    );
    assert!(document.query("#sample swatch").is_none());
    document.set_attribute(node, "class", "active");
    settle(&mut document);
    assert_eq!(
        document
            .virtual_style(node, "swatch", &[])
            .unwrap()
            .background_color,
        Color::rgb(0, 0, 255)
    );
}
