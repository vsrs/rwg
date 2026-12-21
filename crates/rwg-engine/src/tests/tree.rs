//! Native tree behavior, identity and authored DOM ownership.

use super::*;

fn tree(markup: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(500.0, 300.0));
    doc.load_html(&format!("<style>body{{margin:0}}ul[type=tree]{{width:300px;height:240px;overflow:auto}}</style>{markup}"));
    doc.pump(&mut m());
    doc
}

fn handle(doc: &Document) -> crate::tree::TreeHandle {
    doc.tree_handle(doc.query("#t").unwrap()).unwrap()
}
fn key(doc: &mut Document, k: NamedKey, mods: Modifiers) {
    doc.key_down(k, Code::Unidentified, mods, false);
    doc.pump(&mut m());
}

const ITEMS: &str = "<ul type=tree id=t selection=multiple><li id=a key=a expanded>Alpha<ul><li id=b key=b>Beta</li><li id=c key=c>Charlie</li></ul></li><li id=d key=d>Delta</li></ul>";

fn row(doc: &Document, id: &str) -> rwg_layout::NativeRow {
    doc.inner.borrow().layout.native_rows[&doc.query(id).unwrap()]
}
fn center(r: Rect) -> Point {
    Point::new(r.x + r.w * 0.5, r.y + r.h * 0.5)
}
fn click(doc: &mut Document, p: Point, mods: Modifiers) {
    doc.pointer_down(p, MouseButton::Left, mods);
    doc.pointer_up(p, MouseButton::Left, mods);
    doc.pump(&mut m());
}

#[test]
fn caption_geometry_excludes_children_and_content_stretches() {
    let doc = tree(
        "<ul type=tree id=t><li id=a expanded><span role=label>Folder</span><ul><li id=b>File</li></ul></li></ul>",
    );
    let a = row(&doc, "#a");
    let b = row(&doc, "#b");
    assert!(a.row.bottom() <= b.row.y + 0.01);
    assert!((a.content.right() - a.row.right()).abs() < 0.01);
    assert!(a.content.w > 200.0);
    assert!(doc.box_of(doc.query("#a").unwrap()).unwrap().h > a.row.h);
}

#[test]
fn default_disclosure_hit_box_stretches_to_the_full_caption_height() {
    let doc = tree(
        "<style>ul[type=tree] content{line-height:32px;padding:4px}</style><ul type=tree id=t><li id=a expanded>Folder<ul><li>File</li></ul></li></ul>",
    );
    let r = row(&doc, "#a");
    assert!(r.row.h >= 40.0);
    assert_eq!(r.expander.y, r.row.y);
    assert_eq!(r.expander.h, r.row.h);
    let doc = tree(
        "<style>ul[type=tree] expander{height:16px;min-height:0}</style><ul type=tree id=t><li id=a>File</li></ul>",
    );
    assert_eq!(row(&doc, "#a").expander.h, 16.0);
    let doc = tree(
        "<ul type=tree id=t><li id=a><span role=expander style='display:none'>+</span><span role=label>Caption</span></li></ul>",
    );
    assert!(doc.box_of(doc.query("#a").unwrap()).is_some());
    assert_eq!(row(&doc, "#a").expander.w, 0.0);
}

#[test]
fn row_box_styles_and_explicit_content_flex_override_reach_layout() {
    let doc = tree(
        "<style>ul[type=tree] row{min-height:44px;padding:3px;box-sizing:border-box}ul[type=tree] content{flex-grow:0;width:80px}</style><ul type=tree id=t><li id=a>Caption</li></ul>",
    );
    let r = row(&doc, "#a");
    assert_eq!(r.row.h, 44.0);
    assert_eq!(r.content.w, 80.0);
    assert_eq!(r.expander.h, 38.0);
    assert_eq!(r.expander.y, r.row.y + 3.0);
}

#[test]
fn hover_regions_are_independent_and_leave_clears_them() {
    let mut doc = tree(ITEMS);
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let state = |doc: &Document, n, name| doc.dom().has_state(n, rwg_dom::State::custom(name));
    let ar = row(&doc, "#a");
    let br = row(&doc, "#b");
    doc.pointer_moved(
        Point::new(ar.content.right() - 3.0, center(ar.content).y),
        Default::default(),
        0,
    );
    doc.pump(&mut m());
    assert!(state(&doc, a, "tree-content-hover"));
    assert!(!state(&doc, a, "tree-expander-hover"));
    doc.pointer_moved(center(ar.expander), Default::default(), 0);
    doc.pump(&mut m());
    assert!(state(&doc, a, "tree-row-hover"));
    assert!(state(&doc, a, "tree-expander-hover"));
    assert!(!state(&doc, a, "tree-content-hover"));
    doc.pointer_moved(center(br.content), Default::default(), 0);
    doc.pump(&mut m());
    assert!(state(&doc, b, "tree-row-hover"));
    assert!(!state(&doc, a, "tree-row-hover"));
    doc.pointer_left();
    doc.pump(&mut m());
    assert!(!state(&doc, b, "tree-row-hover"));
}

#[test]
fn expander_click_preserves_selection_and_drag_out_cancels() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let d = doc.query("#d").unwrap();
    h.select(&mut doc, d, Default::default()).unwrap();
    doc.pump(&mut m());
    let p = center(row(&doc, "#a").expander);
    click(
        &mut doc,
        p,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    assert_eq!(h.selected(&doc), vec![d]);
    doc.pointer_down(p, MouseButton::Left, Default::default());
    doc.pointer_up(
        Point::new(450.0, 280.0),
        MouseButton::Left,
        Default::default(),
    );
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    click(&mut doc, p, Default::default());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
}

#[test]
fn authored_expander_replaces_default_and_uses_its_box() {
    let mut doc = tree(
        "<style>[role=expander]{width:34px!important;padding:4px}</style><ul type=tree id=t><li id=a expanded><span id=x role=expander>+</span><span id=l role=label>Folder</span><ul><li>File</li></ul></li></ul>",
    );
    let a = doc.query("#a").unwrap();
    let x = doc.query("#x").unwrap();
    let r = row(&doc, "#a");
    assert!(r.expander.w >= 34.0);
    assert_eq!(doc.box_of(x).unwrap(), r.expander);
    assert_eq!(
        doc.display_list()
            .cmds()
            .iter()
            .filter(|c| matches!(c,DrawCmd::Text{run,..}if run.text.as_ref()=="+"))
            .count(),
        1
    );
    click(&mut doc, center(r.expander), Default::default());
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    assert_eq!(doc.query("#x"), Some(x));
}

#[test]
fn nested_authored_expander_is_painted_once_without_dom_reparenting() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded><span id=wrapper><span id=x role=expander>+</span><span role=label>Folder</span></span><ul><li>File</li></ul></li></ul>",
    );
    let x = doc.query("#x").unwrap();
    assert_eq!(doc.dom().parent(x), doc.query("#wrapper"));
    assert_eq!(
        doc.display_list()
            .cmds()
            .iter()
            .filter(|c| matches!(c,DrawCmd::Text{run,..}if run.text.as_ref()=="+"))
            .count(),
        1
    );
    let p = center(row(&doc, "#a").expander);
    click(&mut doc, p, Default::default());
    assert!(
        doc.dom()
            .get_attribute(doc.query("#a").unwrap(), "expanded")
            .is_none()
    );
}

#[test]
fn caption_click_policy_selects_and_expands_but_indent_only_selects() {
    let mut doc = tree(
        "<style>#t{tree-hit-area:row;tree-expand-trigger:content-click}</style><ul type=tree id=t><li id=a>Folder<ul><li>File</li></ul></li></ul>",
    );
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let r = row(&doc, "#a");
    click(
        &mut doc,
        Point::new(0.5, center(r.row).y),
        Default::default(),
    );
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    click(&mut doc, center(r.content), Default::default());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
    assert_eq!(h.selected(&doc), vec![a]);
}

#[test]
fn native_disclosure_resolves_bitmap_backgrounds() {
    let rgba = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]));
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    crate::host::register_scheme(
        rwg_resources::testing::StaticSchemeHandler::new(["app"]).with(
            "app:///tree-expand.png",
            png,
            Some("image/png"),
        ),
    );
    let mut doc = tree(
        "<style>#a expander{content:none;background-image:url(app:///tree-expand.png)}#b expander{content:none;background-image:url(app:///tree-expand.png)}</style><ul type=tree id=t><li id=a>First<ul><li>Child</li></ul></li><li id=b>Bitmap<ul><li>Child</li></ul></li></ul>",
    );
    let count = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .filter(|c| matches!(c, DrawCmd::Image { .. } | DrawCmd::BackgroundImage { .. }))
            .count()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while count(&doc) < 2 && std::time::Instant::now() < deadline {
        doc.pump(&mut m());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(count(&doc), 2);
}

#[test]
fn item_text_mutates_only_owned_label_and_preserves_controls_and_children() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded><span id=i role=icon>*</span><span id=l role=label>Folder</span><button id=e>Action</button><ul id=g><li><span role=label>Child</span></li></ul></li><li id=b><span>Unowned</span></li><li id=c>Plain<ul><li>Nested</li></ul></li></ul>",
    );
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let ids: [NodeId; 4] = ["#i", "#l", "#e", "#g"].map(|s| doc.query(s).unwrap());
    assert_eq!(h.item_text(&doc, a).unwrap(), "Folder");
    h.set_item_text(&mut doc, a, "Renamed").unwrap();
    doc.pump(&mut m());
    assert_eq!(h.item_text(&doc, a).unwrap(), "Renamed");
    assert_eq!(["#i", "#l", "#e", "#g"].map(|s| doc.query(s).unwrap()), ids);
    let b = doc.query("#b").unwrap();
    assert!(h.set_item_text(&mut doc, b, "Lost").is_err());
    assert!(doc.dom().text_content(b).contains("Unowned"));
    let c = doc.query("#c").unwrap();
    h.set_item_text(&mut doc, c, "Simple").unwrap();
    assert_eq!(h.item_text(&doc, c).unwrap(), "Simple");
    assert!(doc.dom().tree_group(c).is_some());
}

#[cfg(feature = "script")]
#[test]
fn authored_js_item_text_is_synchronous_and_preserves_composite_identity() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a key=a><span role=icon id=i>*</span><span role=label>Name</span><button id=b>Action</button></li></ul>",
    );
    let icon = doc.query("#i").unwrap();
    let button = doc.query("#b").unwrap();
    assert_eq!(doc.eval_script("let tree=document.querySelector('#t');tree.setItemText('a','New');tree.getItemText('a')").unwrap(),"\"New\"");
    assert_eq!(doc.query("#i"), Some(icon));
    assert_eq!(doc.query("#b"), Some(button));
}

#[test]
fn content_font_padding_and_selected_color_reach_actual_text() {
    let mut doc = tree(
        "<style>ul[type=tree] content{font-size:24px;padding:7px}ul[type=tree] selection{color:#123456}#explicit{color:#abcdef}</style><ul type=tree id=t><li id=a expanded><span role=label>Caption</span><span id=explicit>Explicit</span><ul><li id=b>Child</li></ul></li></ul>",
    );
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    h.select(&mut doc, a, Default::default()).unwrap();
    doc.pump(&mut m());
    let r = row(&doc, "#a");
    assert!(r.row.h >= 38.0);
    assert!((r.inner.x - r.content.x - 7.0).abs() < 0.01);
    let colors: Vec<_> = doc
        .display_list()
        .cmds()
        .iter()
        .filter_map(|c| {
            if let DrawCmd::Text { run, .. } = c {
                Some((run.text.to_string(), run.font_size, run.color))
            } else {
                None
            }
        })
        .collect();
    assert!(
        colors
            .iter()
            .any(|(t, s, c)| t.contains("Caption") && *s == 24.0 && c.r == 0x12)
    );
    assert!(
        colors
            .iter()
            .any(|(t, _, c)| t.contains("Explicit") && c.r == 0xab)
    );
    assert!(
        colors
            .iter()
            .any(|(t, _, c)| t.contains("Child") && c.r != 0x12)
    );
}

#[test]
fn hierarchy_lines_can_be_switched_off_without_stale_paint() {
    let mut doc = tree(
        "<style>ul[type=tree]{tree-lines:branches}ul[type=tree] line{border:1px dotted #123456}</style><ul type=tree id=t><li expanded>Folder<ul><li>A</li><li>B</li></ul></li></ul>",
    );
    let painted =
        |doc: &Document| format!("{:?}", doc.display_list().cmds()).contains("r: 18, g: 52, b: 86");
    assert!(painted(&doc));
    let t = doc.query("#t").unwrap();
    doc.set_attribute(t, "style", "tree-lines:none");
    doc.pump(&mut m());
    assert!(!painted(&doc));
}

fn hierarchy_strokes(doc: &Document, horizontal: bool) -> Vec<Rect> {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|cmd| match cmd {
            DrawCmd::Border { outer, border, .. }
                if (if horizontal {
                    border.color_top.r == 0x12 && border.widths.top > 0.0
                } else {
                    border.color_left.r == 0x65 && border.widths.left > 0.0
                }) =>
            {
                Some(*outer)
            }
            _ => None,
        })
        .collect()
}

#[test]
fn active_parent_marks_one_rail_and_keeps_the_full_active_path() {
    let mut doc = tree(
        "<style>#t{tree-lines:guides}#t line.active-path.active-parent{border-color:#654321}</style>\
         <ul type=tree id=t><li id=project expanded>Project<ul>\
         <li id=src expanded>src<ul><li id=a>A</li><li id=b>B</li></ul></li>\
         <li id=tests expanded>tests<ul><li id=c>C</li></ul></li>\
         </ul></li></ul>",
    );
    let tree = handle(&doc);
    for (item, folder, count) in [("#a", "#src", 2), ("#c", "#tests", 1)] {
        let node = doc.query(item).unwrap();
        tree.select(&mut doc, node, Modifiers::default()).unwrap();
        doc.pump(&mut m());
        let lines = hierarchy_strokes(&doc, false);
        assert_eq!(lines.len(), count);
        let x = center(row(&doc, folder).expander).x;
        assert!(lines.iter().all(|r| (center(*r).x - x).abs() < 0.01));
        assert_eq!(lines[0].y, row(&doc, item).row.y);
    }
    let root_item = doc.query("#project").unwrap();
    tree.select(&mut doc, root_item, Modifiers::default())
        .unwrap();
    doc.pump(&mut m());
    assert!(hierarchy_strokes(&doc, false).is_empty());
}

#[test]
fn branch_joints_follow_the_first_caption_line_and_css_offsets() {
    let mut doc = tree(
        "<style>#t{tree-lines:branches}#t content{line-height:20px}#t line.horizontal{border-color:#123456;top:var(--joint,0px)}#t line.vertical{border-color:#654321}.detail{display:block;line-height:16px}</style><ul type=tree id=t><li id=a><span role=label>File</span></li><li id=b><span role=label>Longer file</span><span class=detail>Another description</span></li></ul>",
    );
    let a = row(&doc, "#a");
    let b = row(&doc, "#b");
    let strokes = hierarchy_strokes(&doc, true);
    assert_eq!(strokes.len(), 2);
    let joint = |r: Rect| r.y + r.h * 0.5;
    let initial = joint(strokes[1]);
    assert!((joint(strokes[0]) - a.inner.y - (initial - b.inner.y)).abs() < 0.01);
    assert!(initial < b.row.y + b.row.h * 0.5 - 2.0);
    for (css, shift) in [("4px", 4.0), ("calc(10% + 2px)", b.row.h * 0.1 + 2.0)] {
        let t = doc.query("#t").unwrap();
        doc.set_attribute(t, "style", &format!("--joint:{css}"));
        doc.pump(&mut m());
        let strokes = hierarchy_strokes(&doc, true);
        let moved = joint(strokes[1]);
        assert!((moved - initial - shift).abs() < 0.02, "{css}: {moved}");
        assert!(
            hierarchy_strokes(&doc, false)
                .iter()
                .any(|r| { r.y >= b.row.y && (r.bottom() - moved).abs() < 0.02 })
        );
    }
    let item = doc.query("#b").unwrap();
    doc.set_attribute(item, "style", "--joint:-3px");
    doc.pump(&mut m());
    let moved = joint(hierarchy_strokes(&doc, true)[1]);
    assert!((moved - initial + 3.0).abs() < 0.02);
}

#[test]
fn guides_leave_gaps_for_native_and_transformed_authored_disclosures() {
    let mut doc = tree(
        "<style>#t{tree-lines:guides}#t line{border-color:#654321}#x{height:12px;min-height:0;align-self:center;transform:rotate(90deg)}</style><ul type=tree id=t><li id=a expanded>Folder<ul><li id=b>File</li></ul></li><li id=c expanded><span id=x role=expander>+</span><span role=label>Custom</span><ul><li>Other file</li></ul></li></ul>",
    );
    let strokes = hierarchy_strokes(&doc, false);
    assert!(!strokes.is_empty());
    let native = row(&doc, "#a").expander;
    let authored = row(&doc, "#c").expander;
    let d = doc.inner.borrow();
    let cs = &d.styles[&doc.query("#x").unwrap()];
    let authored = rwg_paint::transform_matrix(cs, authored)
        .unwrap()
        .transform_rect_bounds(authored);
    for gap in [native, authored] {
        assert!(
            strokes.iter().all(|r| r.intersection(gap).is_none()),
            "{gap:?}: {strokes:?}"
        );
    }
    let child = row(&doc, "#b").row;
    assert!(
        strokes
            .iter()
            .any(|r| r.y >= child.y && r.y < child.bottom())
    );
    drop(d);
    let x = doc.query("#x").unwrap();
    doc.set_attribute(x, "style", "visibility:hidden");
    doc.pump(&mut m());
    assert!(
        hierarchy_strokes(&doc, false)
            .iter()
            .any(|r| r.intersects(authored))
    );
}

#[test]
fn matching_native_and_authored_expander_slots_share_the_branch_column() {
    let doc = tree(
        "<style>*{box-sizing:border-box}li{line-height:26px}[role=label]{padding:2px 6px}#t expander{width:16px;height:16px;align-self:center;margin:3px 2px;border:1px solid black;font-size:12px;line-height:14px}#t [role=expander]{width:16px;height:16px;align-self:center;margin:3px 2px}</style><ul type=tree id=t><li id=a expanded><span role=label>Native</span><ul><li>Child</li></ul></li><li id=b expanded><span role=expander>+</span><span role=label>Custom</span><ul><li>Child</li></ul></li></ul>",
    );
    let native = row(&doc, "#a");
    let authored = row(&doc, "#b");
    assert_eq!(
        center(native.expander).x,
        center(authored.expander).x,
        "{native:?} {authored:?}"
    );
    assert_eq!(native.content.x, authored.content.x);
}

#[test]
#[cfg(feature = "rtl")]
fn transformed_rtl_expander_and_inline_label_have_correct_hits() {
    let mut doc = tree(
        "<style>#t{direction:rtl;transform:translate(30px,20px)}</style><ul type=tree id=t><li id=a expanded><span role=label id=l>Folder</span><ul><li>File</li></ul></li></ul>",
    );
    let a = doc.query("#a").unwrap();
    let r = row(&doc, "#a");
    assert!(
        r.expander.x > r.content.x,
        "geometry={r:?}; owner={:?}; row={:?}",
        doc.inner.borrow().styles[&a].direction,
        doc.inner.borrow().styles[&a].tree.as_ref().map(|t| (
            t.row.display,
            t.row.flex_direction,
            t.row.direction
        ))
    );
    let mut p = center(r.expander);
    p.x += 30.0;
    p.y += 20.0;
    click(&mut doc, p, Default::default());
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    assert!(
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c,DrawCmd::Text{run,..}if run.text.as_ref()=="\u{25c2}"))
    );
}

#[test]
fn prevent_default_and_lost_capture_cancel_disclosure() {
    let mut doc = tree(ITEMS);
    let a = doc.query("#a").unwrap();
    let p = center(row(&doc, "#a").expander);
    doc.on(a, EventKind::MouseDown, |_, e| e.prevent_default());
    click(&mut doc, p, Default::default());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
    let mut doc = tree(ITEMS);
    let a = doc.query("#a").unwrap();
    let p = center(row(&doc, "#a").expander);
    doc.pointer_down(p, MouseButton::Left, Default::default());
    doc.release_pointer_capture(doc.pointer_capture_element().unwrap());
    doc.pointer_up(p, MouseButton::Left, Default::default());
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
}

#[test]
fn disclosure_release_cannot_activate_a_row_clipped_by_an_ancestor() {
    let mut doc = tree(
        "<div id=clip style='height:40px;overflow:hidden'><ul type=tree id=t><li id=a expanded>Folder<ul><li>File</li></ul></li></ul></div>",
    );
    let a = doc.query("#a").unwrap();
    let clip = doc.query("#clip").unwrap();
    let p = center(row(&doc, "#a").expander);
    doc.pointer_down(p, MouseButton::Left, Default::default());
    doc.set_attribute(clip, "style", "height:4px;overflow:hidden");
    doc.pump(&mut m());
    doc.pointer_up(p, MouseButton::Left, Default::default());
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
}

#[test]
fn invalid_tree_css_uses_diagnostics_and_preserves_previous_valid_declaration() {
    let mut doc = Document::new();
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl rwg_diagnostics::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
            self.0.lock().unwrap().push(d.message.to_string());
        }
    }
    doc.diagnostics()
        .set_sink(std::sync::Arc::new(Sink(messages.clone())));
    doc.load_html("<style>#t{tree-lines:BRANCHES;tree-lines:invalid;tree-hit-area:row}</style><ul type=tree id=t><li>A</li></ul>");
    doc.pump(&mut m());
    let t = doc.query("#t").unwrap();
    assert_eq!(
        doc.inner.borrow().styles[&t].raw_get("tree-lines"),
        Some("branches")
    );
    assert!(
        messages
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("tree-lines: invalid"))
    );
}

#[test]
fn row_only_hover_rules_repaint_even_when_content_style_does_not_change() {
    let mut doc = tree(
        "<style>ul[type=tree] row:hover{background:#123456}</style><ul type=tree id=t><li id=a>Caption</li></ul>",
    );
    let has = |d: &Document| {
        d.display_list().cmds().iter().any(|c|matches!(c,DrawCmd::FillRect{color,..}if color.r==0x12&&color.g==0x34&&color.b==0x56))
    };
    assert!(!has(&doc));
    doc.pointer_moved(center(row(&doc, "#a").content), Default::default(), 0);
    doc.pump(&mut m());
    assert!(has(&doc));
    doc.pointer_left();
    doc.pump(&mut m());
    assert!(!has(&doc));
}

#[test]
fn presentation_changes_preserve_native_composition_and_editor_identity() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded><span role=label>Name</span><input id=e value=draft><ul><li>Child</li></ul></li></ul>",
    );
    let e = doc.query("#e").unwrap();
    let t = doc.query("#t").unwrap();
    doc.set_focus(Some(e), true);
    doc.composition(crate::events::Composition::Start);
    doc.set_attribute(t, "style", "tree-lines:guides;tree-selection-area:row");
    doc.pointer_moved(center(row(&doc, "#a").expander), Default::default(), 0);
    doc.pump(&mut m());
    assert_eq!(doc.focused(), Some(e));
    assert_eq!(doc.query("#e"), Some(e));
    assert_eq!(doc.inner.borrow().composition_origin, Some(e));
    assert_eq!(doc.dom().get_attribute(e, "value"), Some("draft"));
    doc.composition(crate::events::Composition::End);
}

#[cfg(feature = "a11y")]
#[test]
fn accessibility_uses_caption_bounds_and_hides_decorative_roles() {
    let doc = tree(
        "<ul type=tree id=t><li id=a expanded><span role=icon id=i>ICON</span><span role=expander id=x>+</span><span role=label>Folder</span><ul><li>Child</li></ul></li></ul>",
    );
    let update = doc.accessibility_tree(1.0);
    let item = update
        .nodes
        .iter()
        .find(|(_, n)| n.role() == accesskit::Role::TreeItem && n.label() == Some("Folder"))
        .unwrap();
    assert!(
        item.1.bounds().unwrap().height() < doc.box_of(doc.query("#a").unwrap()).unwrap().h as f64
    );
    assert!(!update.nodes.iter().any(|(_, n)| n.value() == Some("ICON")));
}

#[test]
fn focus_uses_item_state_and_active_selection_without_an_outer_frame() {
    let mut doc = tree(
        "<style>ul[type=tree] selection{background:#010203}ul[type=tree] selection.focused{background:#040506}</style><ul type=tree id=t><li id=a>Caption</li></ul>",
    );
    let h = handle(&doc);
    let row = doc.query("#a").unwrap();
    h.select(&mut doc, row, Default::default()).unwrap();
    doc.set_focus(Some(h.node()), true);
    doc.pump(&mut m());
    assert!(matches!(
        doc.inner.borrow().styles[&h.node()].rare().outline_style,
        rwg_css::properties::BorderStyle::None
    ));
    let has_color = |doc: &Document, r, g, b| {
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c,DrawCmd::FillRect{color,..}if color.r==r&&color.g==g&&color.b==b))
    };
    assert!(has_color(&doc, 4, 5, 6));
    doc.set_focus(None, false);
    doc.pump(&mut m());
    assert!(has_color(&doc, 1, 2, 3));
    assert!(!has_color(&doc, 4, 5, 6));
}

#[test]
fn selection_paints_below_captions_and_native_input() {
    let mut doc = tree(
        "<style>ul[type=tree] selection{background:#123456}</style><ul type=tree id=t><li id=a>Caption <input id=e value=draft></li></ul>",
    );
    let h = handle(&doc);
    let row = doc.query("#a").unwrap();
    h.select(&mut doc, row, Default::default()).unwrap();
    let editor = doc.query("#e").unwrap();
    doc.set_focus(Some(editor), true);
    doc.pump(&mut m());
    let commands = doc.display_list().cmds();
    let fill=commands.iter().position(|c|matches!(c,DrawCmd::FillRect{color,..}if color.r==0x12&&color.g==0x34&&color.b==0x56)).expect("selection background was not painted");
    let caption = commands
        .iter()
        .position(|c| matches!(c,DrawCmd::Text{run,..}if run.text.contains("Caption")))
        .unwrap();
    let input = commands
        .iter()
        .position(|c| matches!(c,DrawCmd::Text{run,..}if run.text.contains("draft")))
        .unwrap();
    assert!(
        fill < caption && fill < input,
        "selection covered row content"
    );
}

#[test]
fn authored_collapse_preserves_application_listeners() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded>Folder<ul><li><button id=b>Action</button></li></ul></li></ul>",
    );
    let h = handle(&doc);
    let folder = doc.query("#a").unwrap();
    let button = doc.query("#b").unwrap();
    let count = std::rc::Rc::new(std::cell::Cell::new(0));
    let observed = count.clone();
    doc.on(button, EventKind::Click, move |_, _| {
        observed.set(observed.get() + 1)
    });
    h.set_expanded(&mut doc, folder, false).unwrap();
    doc.pump(&mut m());
    h.set_expanded(&mut doc, folder, true).unwrap();
    doc.pump(&mut m());
    doc.dispatch_event(Event::new(EventKind::Click, button));
    assert_eq!(count.get(), 1);
}

#[test]
fn authored_tree_collapses_without_removing_widgets_or_nodes() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded>Folder<ul id=g><li id=b>File <input id=e value=draft></li></ul></li></ul>",
    );
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let e = doc.query("#e").unwrap();
    assert!(doc.box_of(b).is_some());
    h.set_expanded(&mut doc, a, false).unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.query("#b"), Some(b));
    assert_eq!(doc.query("#e"), Some(e));
    assert!(doc.box_of(b).is_none());
    assert!(!crate::events::is_focusable(&doc.dom(), e));
    h.set_expanded(&mut doc, a, true).unwrap();
    doc.pump(&mut m());
    assert!(doc.box_of(b).is_some());
    assert_eq!(doc.dom().get_attribute(e, "value"), Some("draft"));
}

#[test]
fn keyboard_follows_preorder_and_collapse_keeps_hidden_selection() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let t = h.node();
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    doc.set_focus(Some(t), true);
    key(&mut doc, NamedKey::ArrowDown, Default::default());
    assert_eq!(h.active(&doc), Some(b));
    assert_eq!(h.selected(&doc), vec![b]);
    h.set_expanded(&mut doc, a, false).unwrap();
    doc.pump(&mut m());
    assert_eq!(h.active(&doc), Some(a));
    assert_eq!(h.selected(&doc), vec![b]);
    key(&mut doc, NamedKey::ArrowRight, Default::default());
    key(&mut doc, NamedKey::ArrowRight, Default::default());
    assert_eq!(h.active(&doc), Some(b));
    key(&mut doc, NamedKey::End, Default::default());
    assert_eq!(h.active(&doc), doc.query("#d"));
}

#[test]
fn range_and_control_focus_are_independent() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let c = doc.query("#c").unwrap();
    let d = doc.query("#d").unwrap();
    h.select(&mut doc, a, Default::default()).unwrap();
    h.select(
        &mut doc,
        c,
        Modifiers {
            shift: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(h.selected(&doc), vec![a, doc.query("#b").unwrap(), c]);
    doc.set_focus(Some(h.node()), true);
    key(
        &mut doc,
        NamedKey::ArrowDown,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    );
    assert_eq!(h.active(&doc), Some(d));
    assert_eq!(h.selected(&doc).len(), 3);
    h.select(
        &mut doc,
        c,
        Modifiers {
            ctrl: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(h.selected(&doc).len(), 2);
}

#[test]
fn keyed_authored_replacement_keeps_selection_and_expansion() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let b = doc.query("#b").unwrap();
    h.select(&mut doc, b, Default::default()).unwrap();
    doc.set_inner_html(h.node(),"<li key=d>Delta</li><li id=newa key=a>Renamed<ul><li id=newb key=b>Beta updated</li></ul></li>");
    doc.pump(&mut m());
    assert_eq!(h.selected(&doc), vec![doc.query("#newb").unwrap()]);
    assert!(
        doc.dom()
            .get_attribute(doc.query("#newa").unwrap(), "expanded")
            .is_some()
    );
    assert!(doc.box_of(doc.query("#newb").unwrap()).is_some());
}

#[test]
fn nested_tree_has_independent_events_and_state() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=outer>Outer<ul type=tree id=inner><li id=i>Inner</li><li id=j>Other</li></ul></li></ul>",
    );
    let outer = handle(&doc);
    let inner = doc.tree_handle(doc.query("#inner").unwrap()).unwrap();
    doc.set_focus(Some(inner.node()), true);
    key(&mut doc, NamedKey::ArrowDown, Default::default());
    assert_eq!(inner.active(&doc), doc.query("#j"));
    assert!(outer.selected(&doc).is_empty());
    #[cfg(feature = "a11y")]
    assert_eq!(
        doc.dom()
            .get_attribute(doc.query("#inner").unwrap(), "role"),
        Some("tree")
    );
}

#[test]
fn embedded_input_owns_keyboard_and_preserves_draft() {
    let mut doc =
        tree("<ul type=tree id=t><li id=a><input id=e value=abc></li><li id=b>Beta</li></ul>");
    let h = handle(&doc);
    let e = doc.query("#e").unwrap();
    doc.set_focus(Some(e), true);
    doc.text_input("x");
    let before = doc.dom().get_attribute(e, "value").map(str::to_owned);
    assert!(before.as_ref().is_some_and(|s| s.contains('x')));
    key(&mut doc, NamedKey::ArrowDown, Default::default());
    assert_eq!(doc.focused(), Some(e));
    assert!(h.selected(&doc).is_empty());
    assert_eq!(doc.dom().get_attribute(e, "value"), before.as_deref());
}

#[test]
fn no_selection_keeps_keyboard_navigation() {
    let mut doc = tree("<ul type=tree id=t selection=none><li id=a>A</li><li id=b>B</li></ul>");
    let h = handle(&doc);
    doc.set_focus(Some(h.node()), true);
    key(&mut doc, NamedKey::ArrowDown, Default::default());
    assert_eq!(h.active(&doc), doc.query("#b"));
    assert!(h.selected(&doc).is_empty());
}

#[test]
fn duplicate_keys_and_invalid_selection_use_diagnostics_without_repeating() {
    #[derive(Clone)]
    struct Sink(std::sync::Arc<std::sync::Mutex<Vec<String>>>);
    impl rwg_diagnostics::DiagnosticSink for Sink {
        fn emit(&self, d: &rwg_diagnostics::Diagnostic) {
            self.0.lock().unwrap().push(format!("{d:?}"));
        }
    }
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    crate::host::set_diagnostics(Sink(messages.clone()));
    let mut doc = tree("<ul type=tree id=t selection=bad><li key=x>A</li><li key=x>B</li></ul>");
    let initial = messages.lock().unwrap().len();
    assert_eq!(initial, 2);
    doc.pump(&mut m());
    assert_eq!(messages.lock().unwrap().len(), initial);
    assert!(
        messages
            .lock()
            .unwrap()
            .iter()
            .all(|s| s.contains("engine.tree"))
    );
}

#[test]
fn stale_handles_cannot_address_reloaded_tree() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    doc.load_html(ITEMS);
    doc.pump(&mut m());
    assert!(h.set_expanded(&mut doc, a, false).is_err());
}

#[test]
fn typeahead_skips_collapsed_descendants() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    doc.set_focus(Some(h.node()), true);
    doc.key_down(
        Key::char('d'),
        Code::Unidentified,
        Default::default(),
        false,
    );
    doc.pump(&mut m());
    assert_eq!(h.active(&doc), doc.query("#d"));
}

#[test]
fn native_composition_blocks_collapse_until_its_origin_finishes() {
    let mut doc = tree(
        "<ul type=tree id=t><li id=a expanded>A<ul><li><input id=e value=draft></li></ul></li></ul>",
    );
    let h = handle(&doc);
    let a = doc.query("#a").unwrap();
    let e = doc.query("#e").unwrap();
    doc.set_focus(Some(e), true);
    doc.composition(crate::events::Composition::Start);
    assert!(h.set_expanded(&mut doc, a, false).is_err());
    assert!(doc.dom().get_attribute(a, "expanded").is_some());
    doc.composition(crate::events::Composition::End);
    h.set_expanded(&mut doc, a, false).unwrap();
    doc.pump(&mut m());
    assert_eq!(doc.focused(), Some(h.node()));
}

#[test]
fn css_hidden_items_are_skipped_after_style_only_changes() {
    let mut doc = tree(ITEMS);
    let h = handle(&doc);
    let b = doc.query("#b").unwrap();
    doc.set_attribute(b, "style", "display:none");
    doc.pump(&mut m());
    doc.set_focus(Some(h.node()), true);
    key(&mut doc, NamedKey::ArrowDown, Default::default());
    assert_eq!(h.active(&doc), doc.query("#c"));
}

#[cfg(feature = "a11y")]
#[test]
fn native_accessibility_selection_preserves_other_items_when_adding_and_removing() {
    let mut doc = tree(ITEMS);
    let a = doc.query("#a").unwrap();
    let b = doc.query("#b").unwrap();
    let ak = |n| accesskit::NodeId(rwg_dom::node_key(n));
    assert!(doc.accessibility_tree_selection(ak(a), None));
    assert!(doc.accessibility_tree_selection(ak(b), Some(true)));
    doc.pump(&mut m());
    assert_eq!(handle(&doc).selected(&doc), vec![a, b]);
    assert!(doc.accessibility_tree_selection(ak(a), Some(false)));
    doc.pump(&mut m());
    assert_eq!(handle(&doc).selected(&doc), vec![b]);
}

#[cfg(feature = "a11y")]
#[test]
fn accessibility_names_exclude_descendants_and_actions_drive_disclosure() {
    let mut doc = tree(ITEMS);
    let a = doc.query("#a").unwrap();
    let tree = doc.accessibility_tree(1.0);
    let root = tree
        .nodes
        .iter()
        .find(|(_, n)| n.role() == accesskit::Role::Tree)
        .unwrap();
    assert!(root.1.is_multiselectable());
    let (id, item) = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Alpha"))
        .unwrap();
    assert_eq!(item.role(), accesskit::Role::TreeItem);
    assert_eq!(item.level(), Some(0));
    assert_eq!(item.is_expanded(), Some(true));
    assert!(item.supports_action(accesskit::Action::Collapse));
    doc.accessibility_action(&accesskit::ActionRequest {
        action: accesskit::Action::Collapse,
        target_tree: accesskit::TreeId::ROOT,
        target_node: *id,
        data: None,
    });
    doc.pump(&mut m());
    assert!(doc.dom().get_attribute(a, "expanded").is_none());
    assert!(
        !doc.accessibility_tree(1.0)
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Beta"))
    );
}
