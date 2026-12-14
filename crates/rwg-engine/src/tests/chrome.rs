//! Engine tests: the window chrome: `<title>`, the pinned title strip, title-bar commands.

use super::*;

#[test]
fn caption_scheme_respects_css_and_explicit_title_overrides_without_relayout() {
    for mode in ["plain", "custom", "system", "system-light", "system-dark"] {
        for os_dark in [false, true] {
            let fixed = match mode {
                "system-light" => Some(false),
                "system-dark" => Some(true),
                _ => None,
            };
            let mut doc = Document::new();
            doc.set_viewport(Size::new(500.0, 300.0));
            doc.set_dark_mode(fixed.unwrap_or(os_dark));
            let title = if mode == "plain" {
                "<title>Caption</title>".to_string()
            } else {
                format!(
                    "<title type='{mode}' material='mica titlebar'><span>Caption</span></title>"
                )
            };
            doc.load_html(&format!("{title}<style>html{{color-scheme:light dark}}html[data-theme=light]{{color-scheme:light}}html[data-theme=dark]{{color-scheme:dark}}html[data-theme=normal]{{color-scheme:normal}}body{{margin:0}}title{{height:44px}}</style><input id=edit value=retained>"));
            doc.pump(&mut m());
            let root = doc.query("html").unwrap();
            let edit = doc.query("#edit").unwrap();
            doc.set_focus(Some(edit), true);
            doc.pump(&mut m());
            let rect = doc.box_of(edit).unwrap();
            let chrome = doc.title_chrome_mode();
            for system in [os_dark, !os_dark, os_dark] {
                doc.set_dark_mode(fixed.unwrap_or(system));
                for scheme in ["auto", "dark", "light", "dark", "auto", "normal"] {
                    doc.set_attribute(root, "data-theme", scheme);
                    doc.pump(&mut m());
                    let used = match scheme {
                        "dark" => true,
                        "light" | "normal" => false,
                        _ => fixed.unwrap_or(system),
                    };
                    assert_eq!(doc.dark_scheme(), used, "{mode}/{scheme}/{system}");
                    let frame = chrome.map_or(used, |m| m.frame_dark_scheme(used));
                    assert_eq!(frame, fixed.unwrap_or(used), "{mode}/{scheme}/{system}");
                    assert_eq!(
                        doc.dark_mode(),
                        fixed.unwrap_or(system),
                        "CSS must not feed back into the media preference"
                    );
                    assert_eq!(doc.focused(), Some(edit));
                    assert_eq!(
                        doc.box_of(edit).unwrap(),
                        rect,
                        "theme changes must not shift client content"
                    );
                    assert_eq!(doc.dom().get_attribute(edit, "value"), Some("retained"));
                    assert_eq!(doc.title_chrome_mode(), chrome);
                }
            }
        }
    }
}

#[cfg(feature = "script")]
#[test]
fn css_caption_scheme_changes_from_js_without_a_host_bridge() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html("<title type=system material='mica titlebar'><span>Caption</span></title><style>:root[data-theme=dark]{color-scheme:dark}:root[data-theme=light]{color-scheme:light}</style><input id=edit value=retained>");
    doc.pump(&mut m());
    let edit = doc.query("#edit").unwrap();
    doc.set_focus(Some(edit), true);
    doc.text_input(" edited");
    let edited = doc
        .eval_script("document.querySelector('#edit').value")
        .unwrap();
    assert_ne!(edited, "\"retained\"");
    for (theme, expected) in [
        ("dark", true),
        ("light", false),
        ("dark", true),
        ("light", false),
    ] {
        doc.eval_script(&format!(
            "document.documentElement.setAttribute('data-theme','{theme}')"
        ))
        .unwrap();
        doc.pump(&mut m());
        assert_eq!(doc.dark_scheme(), expected);
        assert_eq!(
            doc.title_chrome_mode()
                .unwrap()
                .frame_dark_scheme(doc.dark_scheme()),
            expected
        );
        assert_eq!(doc.focused(), Some(edit));
        assert_eq!(
            doc.eval_script("document.querySelector('#edit').value")
                .unwrap(),
            edited
        );
    }
}

#[test]
fn maximized_caption_inset_keeps_content_visible_and_body_below_frame() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html("<style>body{margin:0}title{display:flex}.bar{display:flex;flex:1}button{width:36px;padding:0;border:0}</style><title type=system><div class=bar><button id=action>...</button></div></title><div id=page>page</div>");
    doc.set_chrome_reserved(0.0, 140.0);
    doc.set_chrome_min_height(37.0);
    doc.pump(&mut m());
    let action = doc.query("#action").unwrap();
    let normal = doc.box_of(action).unwrap();
    doc.set_chrome_min_height(28.0);
    doc.set_chrome_top_inset(9.0);
    doc.pump(&mut m());
    let maximized = doc.box_of(action).unwrap();
    assert_eq!(
        maximized.y, 9.0,
        "the hidden native frame is not authored content"
    );
    assert_eq!(maximized.h, 28.0);
    assert_eq!(
        doc.title_chrome_content_height(),
        Some(37.0),
        "composition still covers the entire native frame"
    );
    assert!(doc.box_of(doc.query("#page").unwrap()).unwrap().y >= 37.0);
    assert_eq!(
        doc.hit_test_chrome(Point::new(maximized.x + 5.0, maximized.y + 5.0)),
        ChromeHit::Client
    );
    doc.set_chrome_min_height(37.0);
    doc.set_chrome_top_inset(0.0);
    doc.pump(&mut m());
    assert_eq!(
        doc.box_of(action).unwrap(),
        normal,
        "restore returns the original content geometry"
    );
}

#[test]
fn title_found_by_tag_name_and_chrome_mode_from_content_and_type() {
    // ADR-0058
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html("<title>Plain</title><div>content</div>");
    assert_eq!(doc.title().as_deref(), Some("Plain"));
    assert_eq!(
        doc.title_chrome_mode(),
        None,
        "plain text => standard title bar"
    );

    doc.load_html("<title>Tab <b>one</b></title>");
    // markup: the title is a `[role=label]`'s, and there's none (ADR-0216)
    assert_eq!(doc.title(), None);
    assert_eq!(
        doc.title_chrome_mode(),
        Some(TitleChromeMode::Custom),
        "element children, no `type` => custom (the default)"
    );

    doc.load_html("<title type=custom>Tab <b>one</b></title>");
    assert_eq!(doc.title_chrome_mode(), Some(TitleChromeMode::Custom));

    doc.load_html("<title type=system><span>x</span></title>");
    assert_eq!(
        doc.title_chrome_mode(),
        Some(TitleChromeMode::System(ThemePreference::Auto))
    );

    doc.load_html("<div>no title at all</div>");
    assert_eq!(doc.title(), None);
    assert_eq!(doc.title_chrome_mode(), None);
}

#[test]
fn title_material_is_independent_of_chrome_mode() {
    // ADR-0058 follow-up: `material` is its own attribute, readable even
    // on a plain-text `<title>` with no custom chrome at all; a list of
    // names, lowercased, the hosts' to know (ADR-0270)
    let mut doc = Document::new();
    doc.load_html("<title material=mica-alt>Plain text</title>");
    assert_eq!(doc.title_chrome_mode(), None, "plain text => no chrome");
    assert_eq!(doc.title_materials(), ["mica-alt"]);

    doc.load_html("<title type=system material=\" Mica-Alt\tSIDEBAR \"><span>x</span></title>");
    assert_eq!(
        doc.title_chrome_mode(),
        Some(TitleChromeMode::System(ThemePreference::Auto))
    );
    assert_eq!(doc.title_materials(), ["mica-alt", "sidebar"]);

    doc.load_html("<title material=\"\">empty</title>");
    assert!(doc.title_materials().is_empty());

    doc.load_html("<title>no material attribute</title>");
    assert!(doc.title_materials().is_empty());

    doc.load_html("<div>no title at all</div>");
    assert!(doc.title_materials().is_empty());
}

#[test]
fn a_host_takes_the_first_material_it_knows_and_warns_when_none() {
    // ADR-0270: each platform's own set; a name of the other's is skipped
    use rwg_diagnostics::{Diagnostic, DiagnosticSink, Diagnostics};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }
    let sink = Arc::new(Recording::default());
    let diagnostics = Diagnostics::new(sink.clone());
    let mac = |n: &str| (n == "sidebar" || n == "titlebar").then(|| n.to_string());
    let asked = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();

    let got = choose_material(
        &asked(&["mica-alt", "sidebar", "titlebar"]),
        "macOS",
        mac,
        &diagnostics,
    );
    assert_eq!(got.as_deref(), Some("sidebar"), "the first known, in order");
    assert!(
        sink.0.lock().unwrap().is_empty(),
        "one known name: no warning"
    );

    assert_eq!(choose_material(&[], "macOS", mac, &diagnostics), None);
    assert!(
        sink.0.lock().unwrap().is_empty(),
        "nothing asked: no warning"
    );

    let got = choose_material(&asked(&["mica", "acrylic"]), "macOS", mac, &diagnostics);
    assert_eq!(got, None);
    let warned = sink.0.lock().unwrap();
    assert_eq!(warned.len(), 1);
    assert_eq!(warned[0].target, "host.material");
    assert!(
        warned[0].message.contains("mica acrylic"),
        "{}",
        warned[0].message
    );
    assert!(warned[0].message.contains("macOS"), "{}", warned[0].message);
}

#[test]
fn type_system_title_background_is_ignored_but_diagnosed() {
    // ADR-0058 point 10: DWM always paints a type=system title's whole
    // strip itself, so a `background` set anywhere in that content is
    // silently never shown -- worth a diagnostic (an author who wrote
    // one almost certainly expected it to render), even though it isn't
    // wrong enough to be an error.
    use rwg_diagnostics::{Diagnostic, DiagnosticSink};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();
    let mut mm = m();

    // A descendant's background, not just the <title> element's own --
    // the common real case (an author styling a `.titlebar` div inside).
    doc.load_html("<title type=system><div style=\"background-color:#222\">x</div></title>");
    doc.pump(&mut mm);
    assert!(
        sink.0
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.target == "engine.chrome"),
        "a background anywhere in a type=system title's content must be diagnosed"
    );
    sink.0.lock().unwrap().clear();

    // No background at all -- no diagnostic.
    doc.load_html("<title type=system><div>x</div></title>");
    doc.pump(&mut mm);
    assert!(
        !sink
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.target == "engine.chrome"),
        "no background set => nothing to diagnose"
    );

    // type=custom draws its own backgrounds normally -- not this rule's
    // business.
    doc.load_html("<title type=custom><div style=\"background-color:#222\">x</div></title>");
    doc.pump(&mut mm);
    assert!(
        !sink
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|d| d.target == "engine.chrome"),
        "type=custom paints its own backgrounds; nothing to diagnose"
    );
}

#[test]
fn chrome_title_lays_out_without_any_author_css_override() {
    // ADR-0058, point 2: "activated automatically" -- an author writing
    // markup inside `<title>` shouldn't also have to remember a
    // `title { display: ... }` rule just to make it visible, even though
    // the UA sheet gives *every* `<title>` `display: none` (`ua.rs`).
    // A plain-text `<title>` must still get none, though: nothing here
    // should make an ordinary page's real (invisible) title bar show up
    // as a stray block in the page.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<title><div id=bar style=\"app-region:drag;height:30px\">\
         <div id=btn style=\"app-region:close;width:20px;height:20px\"></div>\
         </div></title><div id=content>page</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);

    assert_eq!(
        doc.computed_style(doc.query("title").unwrap())
            .unwrap()
            .display,
        rwg_css::properties::Display::Block,
        "UA `display:none` overridden for a title with element children"
    );
    assert!(
        doc.box_of(doc.query("#bar").unwrap()).is_some(),
        "titlebar div got a real box"
    );
    assert!(
        doc.box_of(doc.query("#btn").unwrap()).is_some(),
        "nested button got a real box"
    );
    // the rest of the page must still be pushed down by the titlebar's
    // own height -- the strip is pinned on top and the page lays out
    // below it (ADR-0059).
    let content_y = doc.box_of(doc.query("#content").unwrap()).unwrap().y;
    assert!(
        content_y >= 30.0,
        "content flows below the 30px titlebar, got y={content_y}"
    );

    doc.load_html("<title>Plain</title><div id=content>page</div>");
    let mut mm = m();
    doc.pump(&mut mm);
    assert_eq!(
        doc.computed_style(doc.query("title").unwrap())
            .unwrap()
            .display,
        rwg_css::properties::Display::None,
        "a plain text title stays invisible, exactly like today"
    );
}

/// ADR-0059 fixture: a 30px custom title bar (a button, and a small
/// scroll container of its own), 400px of page content, 300x100 viewport.
fn pinned_title_doc() -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 100.0));
    doc.load_html(
        "<style>body{margin:0} #bar{display:flex;height:30px} \
         #btn{width:20px} #sc{width:100px;overflow:auto} #sc div{height:200px} \
         #content{height:400px} body:window-inactive #bar{background-color:#ff0000}</style>\
         <title><div id=bar style=\"app-region:drag\">\
         <div id=btn style=\"app-region:close\"></div>\
         <div id=sc><div id=inner>x</div></div>\
         </div></title><div id=content>page</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

#[test]
fn pinned_title_is_laid_out_full_width_above_the_page_scrollport() {
    let doc = pinned_title_doc();
    let title = doc.query("title").unwrap();
    let content = doc.query("#content").unwrap();
    // the page overflows -> a reserved page gutter narrows the content...
    let cw = doc.box_of(content).unwrap().w;
    assert!(cw < 300.0, "page gutter reserved, got content w={cw}");
    // ...but never the title strip
    assert_eq!(
        doc.box_of(title).unwrap().w,
        300.0,
        "title spans the full width"
    );
    assert_eq!(
        doc.box_of(content).unwrap().y,
        30.0,
        "page starts below the strip"
    );

    let g = doc
        .scrollbar_geom(doc.document())
        .expect("page v scrollbar");
    assert!(
        g.v_track.y >= 30.0 - 0.01,
        "the page bar starts below the title strip, got y={}",
        g.v_track.y
    );
    assert!(g.v_track.bottom() <= 100.0 + 0.01);
    // a point beside the title's right edge, where the page bar used to be
    assert!(doc.scrollbar_at(Point::new(295.0, 10.0)).is_none());
}

#[test]
fn pinned_title_never_scrolls_with_the_page() {
    let mut doc = pinned_title_doc();
    let mut mm = m();
    let btn = doc.query("#btn").unwrap();
    let content = doc.query("#content").unwrap();
    // range = 30 strip + 400 content - 100 viewport
    let moved = doc.scroll_by(doc.document(), 0.0, 1.0e9);
    assert_eq!(
        moved.y, 330.0,
        "the whole page below the strip is reachable"
    );
    doc.pump(&mut mm);

    // hit-testing: the strip stays put, the page below it moved
    assert_eq!(doc.hit_test(Point::new(10.0, 10.0)), Some(btn));
    assert_eq!(
        doc.hit_test_chrome(Point::new(10.0, 10.0)),
        events::ChromeHit::Close
    );
    assert_eq!(
        doc.hit_test_chrome(Point::new(200.0, 10.0)),
        events::ChromeHit::Drag
    );
    assert_eq!(doc.hit_test(Point::new(10.0, 50.0)), Some(content));
    // viewport geometry for a host's popup anchoring
    assert_eq!(doc.viewport_rect_of(btn).unwrap().y, 0.0);
    assert_eq!(doc.viewport_rect_of(content).unwrap().y, 30.0 - 330.0);

    // page content is clipped out of the strip, and the strip paints on
    // top, outside the page's scroll transform: its `#btn` span is the
    // only one, and comes after the page's last command.
    let key = rwg_dom::node_key(btn);
    let spans: Vec<_> = doc
        .display_list()
        .spans()
        .iter()
        .filter(|s| s.owner == key)
        .collect();
    assert_eq!(spans.len(), 1, "exactly one span for a title element");
    let ckey = rwg_dom::node_key(content);
    let cspan = doc
        .display_list()
        .spans()
        .iter()
        .find(|s| s.owner == ckey)
        .unwrap();
    assert!(
        spans[0].start >= cspan.end,
        "title painted after (over) the page"
    );
}

#[test]
fn scroll_container_inside_pinned_title_scrolls_and_hits_on_its_own() {
    let mut doc = pinned_title_doc();
    let mut mm = m();
    let sc = doc.query("#sc").unwrap();
    let inner = doc.query("#inner").unwrap();
    doc.scroll_by(doc.document(), 0.0, 100.0);
    doc.pump(&mut mm);

    let sb = doc.box_of(sc).unwrap();
    let p = Point::new(sb.x + 5.0, sb.y + 5.0);
    // wheel over it routes to the title's own scroller, not the page
    assert_eq!(doc.scroll_target_at(p, 0.0, 10.0), Some(sc));
    assert_eq!(doc.scroll_by(sc, 0.0, 50.0).y, 50.0);
    doc.pump(&mut mm);
    assert_eq!(doc.hit_test(p), Some(inner));
    assert_eq!(doc.scroll_offset(doc.document()).y, 100.0, "page untouched");

    // its own scrollbar: geometry is in (unscrolled) strip coords and hits
    let g = doc.scrollbar_geom(sc).expect("title scroller has a bar");
    assert!(g.v_track.y < 30.0);
    let part = doc
        .scrollbar_at(g.v_thumb.center())
        .expect("hit title scroller thumb");
    assert_eq!(part.node, sc);
}

#[test]
fn body_level_restyle_repaints_the_pinned_title_strip() {
    // `body:window-inactive #bar` restyles from `<body>`, whose span no
    // longer contains the strip - the strip must still be re-emitted.
    let mut doc = pinned_title_doc();
    let mut mm = m();
    doc.scroll_by(doc.document(), 0.0, 100.0);
    doc.pump(&mut mm);
    let red = rwg_value::Color::rgb(0xff, 0, 0);
    let has_red = |doc: &Document| {
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } if *color == red))
    };
    assert!(!has_red(&doc));
    doc.set_window_active(false);
    let stats = doc.pump_timed(&mut mm);
    assert!(has_red(&doc), "inactive title background repainted");
    let dmg = stats.damage.expect("a state toggle repaints incrementally");
    assert!(
        dmg.y < 30.0,
        "damage covers the unscrolled strip, got {dmg:?}"
    );
    let bar = rwg_dom::node_key(doc.query("#bar").unwrap());
    assert_eq!(
        doc.display_list()
            .spans()
            .iter()
            .filter(|s| s.owner == bar)
            .count(),
        1
    );
}

#[test]
fn chrome_min_height_floors_a_shorter_title_but_never_shrinks_a_taller_one() {
    // ADR-0058 point 8's other half of the gap: a Win32 host tells the
    // engine its native caption cluster's real height so body content
    // never starts *inside* the area `type=system`'s render-level
    // `punch` unconditionally clears every frame -- reported live as a
    // real bug (examples/titlebar/src/system.rs with no explicit `.titlebar`
    // height: its intrinsic ~20px box let `<div id=content>` start well
    // inside the ~40px the host actually reserves for DWM, silently
    // erasing its own top few pixels every frame).
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.load_html(
        "<title><div id=bar style=\"app-region:drag\">short</div></title>\
         <div id=content>page</div>",
    );
    doc.set_chrome_min_height(40.0);
    let mut mm = m();
    doc.pump(&mut mm);

    let title_h = doc.box_of(doc.query("title").unwrap()).unwrap().h;
    assert!(
        title_h >= 40.0 - 0.01,
        "a shorter-than-native title must be floored to the host's \
         min-height, got {title_h}"
    );
    let content_y = doc.box_of(doc.query("#content").unwrap()).unwrap().y;
    assert!(
        content_y >= 40.0 - 0.01,
        "content must flow below the floored height, not the title's \
         own shorter intrinsic one, got y={content_y}"
    );

    // The other direction: real content taller than the floor must win
    // (ADR-0058's still-open "author content taller than the native
    // cluster" case) -- `min-height` only ever raises the floor, never
    // clamps content down to it.
    doc.load_html(
        "<title><div id=bar style=\"app-region:drag;height:80px\">tall</div></title>\
         <div id=content>page</div>",
    );
    doc.set_chrome_min_height(40.0);
    let mut mm = m();
    doc.pump(&mut mm);
    let title_h = doc.box_of(doc.query("title").unwrap()).unwrap().h;
    assert!(
        title_h >= 80.0 - 0.01,
        "taller author content must not be clamped down to the host's \
         floor, got {title_h}"
    );
    assert_eq!(
        doc.title_chrome_content_height(),
        Some(title_h),
        "title_chrome_content_height must report the same real box height \
         a host would read to grow its own extend_frame margin"
    );
}

#[test]
fn title_display_flex_still_lets_a_plain_child_span_the_full_width() {
    // examples/titlebar/src/system.rs sets `title { display: flex }` so its
    // one child (`.titlebar`, no explicit height) stretches to fill
    // `<title>`'s own min-height-floored height (flex's default
    // `align-items: stretch`) instead of sitting stuck to the top of a
    // taller box. That stretch is the *cross* axis (height) for a
    // default row-direction flex container -- the *main* axis (width)
    // does NOT default-stretch a flex item the way ordinary block
    // layout gives every block-level child 100% of its container's
    // width for free. If `.titlebar` quietly shrank to its text's own
    // content width instead, its `app-region: drag` would stop covering
    // most of the caption strip -- a real, easy-to-miss regression this
    // pins directly against `<title>`'s own viewport-derived width.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 100.0));
    doc.load_html(
        "<title style=\"display:flex\">\
         <div id=bar style=\"app-region:drag;flex:1\">x</div></title>\
         <div id=content>page</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let title_w = doc.box_of(doc.query("title").unwrap()).unwrap().w;
    let bar_w = doc.box_of(doc.query("#bar").unwrap()).unwrap().w;
    assert!(
        (bar_w - title_w).abs() < 0.01,
        "a flex title's child, itself given `flex: 1` (as `examples/\
         titlebar/system.rs`'s `.titlebar` now does), must span the \
         full width ({title_w}px) -- got {bar_w}px. A flex title's own \
         default cross-axis stretch only ever covers height; a plain \
         child with no `flex: 1` of its own shrinks to its content \
         width instead (a real regression this pins -- `flex: 1` was \
         initially missing from the example when this test was first \
         written)."
    );
}

#[test]
fn hit_test_chrome_reads_app_region_off_the_ordinary_hit_test_target() {
    // ADR-0058: no ancestor scan -- a plain `none` button on a `drag`
    // background is, at its own pixels, the actual hit-test target
    // already, so it "punches a hole" for free. The viewport holds the
    // page: a wider or taller one would scroll (ADR-0218).
    let mut doc = Document::new();
    doc.set_viewport(Size::new(320.0, 200.0));
    doc.load_html(
        "<div id=bar style=\"app-region:drag;width:300px;height:40px\">\
         <button id=btn style=\"app-region:none;width:20px;height:20px\"></button>\
         </div>\
         <div id=min style=\"app-region:minimize;width:20px;height:20px\"></div>\
         <div id=max style=\"app-region:maximize;width:20px;height:20px\"></div>\
         <div id=close style=\"app-region:close;width:20px;height:20px\"></div>\
         <div id=plain style=\"width:20px;height:20px\"></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);

    let mid = |sel: &str| {
        let n = doc.query(sel).unwrap();
        let b = doc.box_of(n).unwrap();
        Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0)
    };
    assert_eq!(
        doc.hit_test_chrome(mid("#btn")),
        ChromeHit::Client,
        "the button punches a hole"
    );
    assert_eq!(
        doc.hit_test_chrome(Point::new(280.0, 30.0)),
        ChromeHit::Drag,
        "bare drag background"
    );
    assert_eq!(doc.hit_test_chrome(mid("#min")), ChromeHit::Minimize);
    assert_eq!(doc.hit_test_chrome(mid("#max")), ChromeHit::Maximize);
    assert_eq!(doc.hit_test_chrome(mid("#close")), ChromeHit::Close);
    assert_eq!(doc.hit_test_chrome(mid("#plain")), ChromeHit::Client);
    assert_eq!(
        doc.hit_test_chrome(Point::new(-5.0, -5.0)),
        ChromeHit::Client,
        "off the document"
    );
}

#[test]
fn clicking_a_titlebar_button_role_sets_the_pending_chrome_command() {
    // ADR-0058: passive window-level watcher, not a behavior -- fires
    // alongside whatever the author's own listener on the element does.
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 60.0));
    doc.load_html(
        "<div id=min style=\"app-region:minimize;width:20px;height:20px\"></div>\
         <div id=max style=\"app-region:maximize;width:20px;height:20px\"></div>\
         <div id=close style=\"app-region:close;width:20px;height:20px\"></div>\
         <div id=drag style=\"app-region:drag;width:20px;height:20px\"></div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);

    assert!(doc.take_pending_chrome_command().is_none());
    click(&mut doc, "#drag");
    assert!(
        doc.take_pending_chrome_command().is_none(),
        "drag is not a click action"
    );
    click(&mut doc, "#min");
    assert_eq!(
        doc.take_pending_chrome_command(),
        Some(PendingChromeCommand::Minimize)
    );
    assert!(
        doc.take_pending_chrome_command().is_none(),
        "consumed by take"
    );
    click(&mut doc, "#max");
    assert_eq!(
        doc.take_pending_chrome_command(),
        Some(PendingChromeCommand::ToggleMaximize)
    );
    click(&mut doc, "#close");
    assert_eq!(
        doc.take_pending_chrome_command(),
        Some(PendingChromeCommand::Close)
    );
}

#[test]
fn set_window_active_fires_events_and_window_inactive_state_once_per_change() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(100.0, 100.0));
    doc.load_html("<div></div>");
    let mut mm = m();
    doc.pump(&mut mm);
    let body = doc.body();

    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    doc.on_window(EventKind::Deactivate, move |_, _| {
        l.borrow_mut().push("deactivate".to_string())
    });
    let l = log.clone();
    doc.on_window(EventKind::Activate, move |_, _| {
        l.borrow_mut().push("activate".to_string())
    });

    assert!(!doc.dom().has_state(body, StateKind::WindowInactive));
    assert!(doc.set_window_active(false));
    assert!(doc.dom().has_state(body, StateKind::WindowInactive));
    assert_eq!(*log.borrow(), vec!["deactivate"]);
    // no-op / no event if unchanged
    assert!(!doc.set_window_active(false));
    assert_eq!(log.borrow().len(), 1);

    assert!(doc.set_window_active(true));
    assert!(!doc.dom().has_state(body, StateKind::WindowInactive));
    assert_eq!(*log.borrow(), vec!["deactivate", "activate"]);
}

/// ADR-0216: what the window shows, and setting it, for each kind of
/// `<title>`.
#[test]
fn the_title_the_window_shows_and_setting_it() {
    use rwg_diagnostics::{Diagnostic, DiagnosticLevel, DiagnosticSink};
    use std::sync::{Arc, Mutex};
    #[derive(Default)]
    struct Recording(Mutex<Vec<String>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            if d.level >= DiagnosticLevel::Warn {
                self.0.lock().unwrap().push(d.target.to_string());
            }
        }
    }
    let sink = Arc::new(Recording::default());
    crate::host::set_diagnostics(sink.clone());
    let mut doc = Document::new();

    // text, white space collapsed; empty is no title
    doc.load_html("<title>  Report\n  for   May </title><p>x</p>");
    assert_eq!(doc.title().as_deref(), Some("Report for May"));
    doc.set_title("June");
    assert_eq!(doc.title().as_deref(), Some("June"));
    doc.load_html("<title>   </title>");
    assert_eq!(doc.title(), None);

    // none: one is made, in <head>, or first in <html>
    doc.load_html("<head><meta charset=utf-8></head><p>x</p>");
    doc.set_title("Made");
    assert_eq!(doc.title().as_deref(), Some("Made"));
    let t = doc.query("head > title").expect("a <title> in <head>");
    assert_eq!(doc.dom().text_content(t), "Made");
    doc.load_html("<p>x</p>");
    assert_eq!(doc.title(), None);
    doc.set_title("First");
    assert!(doc.query("html > title:first-child").is_some());
    assert_eq!(doc.title().as_deref(), Some("First"));

    // markup: its [role=label]
    doc.load_html(
        "<title><span role=label>Inbox</span><button role=window-close>x</button></title>",
    );
    assert_eq!(doc.title().as_deref(), Some("Inbox"));
    doc.set_title("Inbox (3)");
    assert_eq!(doc.title().as_deref(), Some("Inbox (3)"));
    assert!(sink.0.lock().unwrap().is_empty());

    // markup with no label: shown anyway, with a warning
    doc.load_html("<title><b>Brand</b></title>");
    doc.set_title("Shown");
    assert_eq!(doc.title().as_deref(), Some("Shown"));
    assert_eq!(*sink.0.lock().unwrap(), ["engine.title"]);
}

/// ADR-0216: a platform hears of a title once per change, whoever made it.
#[test]
fn a_title_change_is_reported_once() {
    let mut doc = Document::new();
    doc.load_html("<title>One</title>");
    assert_eq!(doc.take_title_change().as_deref(), Some("One"));
    assert_eq!(doc.take_title_change(), None);
    doc.set_title("Two");
    assert_eq!(doc.take_title_change().as_deref(), Some("Two"));
    // a <title> removed: nothing to report, the window keeps its text
    let t = doc.query("title").unwrap();
    doc.remove(t);
    assert_eq!(doc.title(), None);
    assert_eq!(doc.take_title_change(), None);
}

/// `document.title` in script reads and writes through the same rule; a
/// `<title>` a script adds is found.
#[cfg(feature = "script")]
#[test]
fn script_reads_and_sets_document_title() {
    let mut doc = Document::new();
    doc.load_html("<title>Start</title>");
    assert_eq!(doc.eval_script("document.title").unwrap(), "\"Start\"");
    doc.eval_script("document.title = 'From script'").unwrap();
    assert_eq!(doc.take_title_change().as_deref(), Some("From script"));

    doc.load_html("<p>none</p>");
    assert_eq!(doc.eval_script("document.title").unwrap(), "\"\"");
    doc.eval_script(
        "const t = document.createElement('title'); t.textContent = 'Added'; \
         document.body.appendChild(t)",
    )
    .unwrap();
    assert_eq!(doc.title().as_deref(), Some("Added"));
}

/// The system's caption buttons' room (ADR-0253): the title's content lays
/// out beside it at either end, on top of the title's own padding; a new
/// width relays out; none leaves the title as it was.
#[test]
fn chrome_reserved_keeps_the_title_content_beside_the_caption_buttons() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 200.0));
    doc.load_html(
        "<title type=system><div id=bar style=\"app-region:drag;height:30px\">bar</div></title>\
         <div id=content>page</div>",
    );
    let mut mm = m();
    doc.pump(&mut mm);
    let bar = doc.query("#bar").unwrap();
    let whole = doc.box_of(bar).unwrap();
    assert_eq!((whole.x, whole.w), (0.0, 400.0));

    // the traffic lights at the left
    doc.set_chrome_reserved(70.0, 0.0);
    doc.pump(&mut mm);
    let b = doc.box_of(bar).unwrap();
    assert_eq!((b.x, b.w), (70.0, 330.0));
    // Windows' buttons at the right, the title's own padding kept
    doc.load_html(
        "<title type=system style=\"padding-left:10px\"><div id=bar style=\"height:30px\">bar</div></title>",
    );
    doc.set_chrome_reserved(0.0, 138.0);
    doc.pump(&mut mm);
    let bar = doc.query("#bar").unwrap();
    let b = doc.box_of(bar).unwrap();
    assert_eq!((b.x, b.w), (10.0, 400.0 - 10.0 - 138.0));
    // none again: the whole strip
    doc.set_chrome_reserved(0.0, 0.0);
    doc.pump(&mut mm);
    let b = doc.box_of(bar).unwrap();
    assert_eq!((b.x, b.w), (10.0, 390.0));
}
