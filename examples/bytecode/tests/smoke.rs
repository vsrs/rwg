use rwg::resources::AppAssets;
use rwg::{CrudeText, Document};
use rwg_example_bytecode::{Assets, Bundle};

#[test]
fn explicit_debug_info_always_selects_bytecode() {
    let lines =
        rwg::include_js!("tests/fixtures/debug.js", script, bytecode = lines).into_response();
    assert_eq!(
        lines,
        rwg::include_js!("tests/fixtures/debug.js", script, bytecode = true).into_response()
    );
    let none = rwg::include_js!("tests/fixtures/debug.js", module, bytecode = none).into_response();
    let full = rwg::include_js!("tests/fixtures/debug.js", script, bytecode = full).into_response();
    for (response, name, source) in [
        (none, false, false),
        (lines, true, false),
        (full, true, true),
    ] {
        assert!(response.bytes.starts_with(b"RWGQJBC\0"));
        let contains = |s: &str| response.bytes.windows(s.len()).any(|w| w == s.as_bytes());
        assert_eq!(contains("tests/fixtures/debug.js"), name);
        assert_eq!(contains("debug fixture body"), source);
    }
}

fn settle(doc: &mut Document) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !doc.is_ready() {
        assert!(std::time::Instant::now() < deadline);
        doc.pump(&mut CrudeText);
        std::thread::yield_now();
    }
    doc.pump(&mut CrudeText);
}

#[test]
fn prepared_directory_and_macro_modes_follow_the_consuming_profile() {
    let source =
        rwg::include_js!("tests/fixtures/source-only.js", script, bytecode = false).into_response();
    assert!(
        std::str::from_utf8(&source.bytes)
            .unwrap()
            .contains("not valid JavaScript")
    );
    #[cfg(debug_assertions)]
    assert_eq!(
        rwg::include_js!("tests/fixtures/source-only.js", script).into_response(),
        source
    );
    let expected =
        !cfg!(feature = "source") && (cfg!(feature = "bytecode") || !cfg!(debug_assertions));
    let prepared = Assets;
    let module = prepared.get("modules/main.js").unwrap();
    assert_eq!(
        module.content_type.as_deref() == Some(rwg::resources::MODULE_BYTECODE_MIME),
        expected
    );
    assert_eq!(module.bytes.starts_with(b"RWGQJBC\0"), expected);
    assert_eq!(
        Bundle
            .get("macro.js")
            .unwrap()
            .bytes
            .starts_with(b"RWGQJBC\0"),
        !cfg!(debug_assertions)
    );
    assert!(
        Bundle
            .get("forced.js")
            .unwrap()
            .bytes
            .starts_with(b"RWGQJBC\0")
    );
    assert!(
        !Bundle
            .get("source.js")
            .unwrap()
            .bytes
            .starts_with(b"RWGQJBC\0")
    );
    assert!(prepared.get("not-found").is_none());
    assert!(prepared.get(".rwg-assets.json").is_none());
    assert!(
        prepared.get("single.js").is_none(),
        "ordinary JS must pass include filters"
    );
    let paths = Assets::iter().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(paths.len(), Assets::iter().count());
    assert!(!paths.contains(".rwg-assets.json"));
    assert!(paths.contains("modules/main.js"));
    assert!(paths.contains("page.html"));
    let directory = std::path::Path::new(env!("EXAMPLE_UI"));
    assert!(!directory.join("style.css").exists());
    assert!(!directory.join("sample.png").exists());
    assert_eq!(
        prepared.get("style.css").unwrap().content_type.as_deref(),
        Some("text/css")
    );
}

#[test]
#[ignore = "manual prepared-resource lookup timing probe"]
fn prepared_resource_lookup_cost() {
    #[derive(rust_embed::Embed)]
    #[folder = "$EXAMPLE_UI"]
    struct Prepared;
    #[derive(rust_embed::Embed)]
    #[folder = "assets"]
    struct Original;
    // Keep the raw reference bundle's fixture MIME table explicit.
    let compiled = rwg::resources::RustEmbedAssets::<Prepared>::with_types(&[
        ("modules/counter.js", rwg::resources::MODULE_BYTECODE_MIME),
        ("modules/labels.js", rwg::resources::MODULE_BYTECODE_MIME),
        ("modules/main.js", rwg::resources::MODULE_BYTECODE_MIME),
        ("scripts/start.js", rwg::resources::SCRIPT_BYTECODE_MIME),
    ]);
    let original = rwg::resources::RustEmbedAssets::<Original>::new();
    let bytecode =
        !cfg!(feature = "source") && (cfg!(feature = "bytecode") || !cfg!(debug_assertions));
    let mut results = Vec::new();
    for path in ["modules/main.js", "style.css", "not-found"] {
        let single: &dyn AppAssets = if bytecode && path != "style.css" {
            &compiled
        } else {
            &original
        };
        for (name, assets) in [("single", single), ("derive", &Assets as &dyn AppAssets)] {
            std::hint::black_box(assets.get(path));
            let mut samples = Vec::new();
            for _ in 0..7 {
                let start = std::time::Instant::now();
                for _ in 0..20_000 {
                    std::hint::black_box(assets.get(std::hint::black_box(path)));
                }
                samples.push(start.elapsed().as_nanos() / 20_000);
            }
            samples.sort_unstable();
            results.push((path, name, samples[3]));
        }
    }
    println!("prepared_resource_lookup_ns {results:?}");
}

#[test]
fn packaged_modules_render_handle_clicks_and_reset_on_reload() {
    rwg_example_bytecode::install();
    let page = Assets::get("page.html").unwrap();
    let html = std::str::from_utf8(&page.bytes).unwrap();
    let mut doc = Document::new();
    doc.set_viewport(rwg::Size::new(640.0, 360.0));
    doc.expose("hostNumber", |_, _| Ok(rwg::Value::from(7)))
        .unwrap();
    for _ in 0..3 {
        doc.load_html_with_base(html, rwg::Url::parse("app:///page.html").unwrap());
        settle(&mut doc);
        assert_eq!(
            doc.eval_script("[started,singleLoads,helperWorks,hostNumber(),$('#url').textContent]")
                .unwrap(),
            r#"[42,3,"Count: 42",7,"app:///modules/main.js"]"#
        );
        assert_eq!(
            doc.eval_script("$('.value').textContent").unwrap(),
            "\"Count: 0\""
        );
        let button = doc.query("button").unwrap();
        let rect = doc.box_of(button).unwrap();
        let point = rwg::Point::new(rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        doc.pointer_down(
            point,
            rwg::events::MouseButton::Left,
            rwg::events::Modifiers::default(),
        );
        doc.pointer_up(
            point,
            rwg::events::MouseButton::Left,
            rwg::events::Modifiers::default(),
        );
        doc.pump(&mut CrudeText);
        assert_eq!(
            doc.eval_script("$('.value').textContent").unwrap(),
            "\"Count: 1\""
        );
    }
}

#[test]
#[ignore = "writes a native rendered verification artifact"]
fn render_prepared_bytecode_page() {
    rwg_example_bytecode::install();
    let page = Assets::get("page.html").unwrap();
    let mut doc = Document::new();
    let size = rwg::Size::new(640.0, 360.0);
    doc.set_viewport(size);
    doc.load_html_with_base(
        std::str::from_utf8(&page.bytes).unwrap(),
        rwg::Url::parse("app:///page.html").unwrap(),
    );
    settle(&mut doc);
    #[cfg(target_os = "linux")]
    let mut text = Box::<rwg::linux::Text>::default();
    #[cfg(not(target_os = "linux"))]
    let mut text = rwg_text::default_engine();
    for _ in 0..10 {
        doc.pump(text.as_mut());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    #[cfg(windows)]
    let shot = rwg::win::snapshot(&doc, size, 2.0).unwrap();
    #[cfg(target_os = "macos")]
    let shot = rwg::mac::snapshot(&doc, size, 2.0).unwrap();
    #[cfg(target_os = "linux")]
    let shot = rwg::linux::snapshot(&doc, size, 2.0).unwrap();
    let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&directory).unwrap();
    image::save_buffer(
        directory.join("bytecode-page.png"),
        &shot.rgba,
        shot.width,
        shot.height,
        image::ColorType::Rgba8,
    )
    .unwrap();
}
