//! Regression (`hello`): after scrolling the list, `:hover` on rows piled up on
//! screen and didn't follow the cursor. Root cause was in `rwg-engine`
//! (`PumpStats::damage` in document space, not viewport space), but this
//! exercises it end to end with the **real** DirectWrite measurer - the one
//! thing a headless `rwg-engine` test can't do - so the fragment geometry
//! matches the window.

// the Windows host's DirectWrite measurer (ADR-0237)
#![cfg(windows)]

use rwg_dom::StateKind;
use rwg_engine::Document;
use rwg_engine::events::Modifiers;
use rwg_geom::{Point, Size};

fn hovered(d: &Document, ids: &[rwg_dom::NodeId]) -> Vec<usize> {
    ids.iter()
        .enumerate()
        .filter(|&(_, &n)| d.dom().has_state(n, StateKind::Hover))
        .map(|(i, _)| i)
        .collect()
}

/// count background fills with the hover colour in the current display list
fn hover_fills(d: &Document) -> usize {
    let want = rwg_value::Color::rgb(0xee, 0xf4, 0xff);
    d.display_list()
        .iter()
        .filter(|c| {
            matches!(c,
                rwg_gfx::DrawCmd::FillRect { color, .. }
                | rwg_gfx::DrawCmd::FillRoundRect { color, .. } if *color == want)
        })
        .count()
}

#[test]
fn hover_on_scrolled_text_rows_with_directwrite() {
    let mut d = Document::new();
    d.set_viewport(Size::new(680.0, 220.0));
    // mirrors hello: a fixed-height `overflow:auto` list of padded text rows
    let mut html = String::from(
        "<style>body{margin:0;font-family:system-ui}\
         #list{height:140px;overflow:auto;border:1px solid #d0d7de;border-radius:8px;padding:4px}\
         .item{padding:6px 10px;border-radius:4px}\
         .item:hover{background-color:#eef4ff}</style><div id=list>",
    );
    for i in 0..30 {
        html += &format!("<div class=item id=i{i}>Item {i}</div>");
    }
    html += "</div>";
    d.load_html(&html);

    let mut mm = rwg_text::default_engine();
    d.pump(mm.as_mut());
    let ids: Vec<_> = (0..30)
        .map(|i| d.query(&format!("#i{i}")).unwrap())
        .collect();
    let list = d.query("#list").unwrap();
    let list_box = d.box_of(list).unwrap();

    let check = |d: &Document, ctx: &str| {
        let h = hovered(d, &ids);
        assert!(
            h.len() <= 1,
            "{ctx}: {} rows hovered (want <=1): {h:?}",
            h.len()
        );
        assert!(
            hover_fills(d) <= 1,
            "{ctx}: {} hover fills in the display list (want <=1)",
            hover_fills(d)
        );
    };

    // plain moves on a fresh list
    d.pointer_moved(Point::new(40.0, list_box.y + 15.0), Modifiers::default(), 0);
    d.pump(mm.as_mut());
    assert_eq!(hovered(&d, &ids), vec![0], "fresh move should hover row 0");
    check(&d, "fresh move");
    d.pointer_moved(Point::new(40.0, list_box.y + 60.0), Modifiers::default(), 0);
    d.pump(mm.as_mut());
    check(&d, "second move");

    // scroll, then plain moves - hover must follow, and the pump's damage rect
    // must land inside the list's on-screen box (the bug: doc-space damage)
    d.wheel(
        Point::new(40.0, list_box.y + 60.0),
        0.0,
        90.0,
        Modifiers::default(),
    );
    d.pump(mm.as_mut());
    for y in [15.0f32, 45.0, 75.0, 105.0, 30.0] {
        d.pointer_moved(Point::new(40.0, list_box.y + y), Modifiers::default(), 0);
        let stats = d.pump_timed(mm.as_mut());
        if let Some(dmg) = stats.damage {
            // the bug: doc-space damage sat ~90px *below* the list. A row
            // partly scrolled above the fold may push `dmg.y` slightly
            // negative (harmless, window-clipped) - only the bottom matters.
            assert!(
                dmg.y <= list_box.bottom() && dmg.bottom() <= list_box.bottom() + 2.0,
                "post-scroll move to y={y}: damage {dmg:?} is below the list box \
                 {list_box:?} - not scroll-corrected"
            );
        }
        check(&d, &format!("post-scroll move y={y}"));
    }
}
