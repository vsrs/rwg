//! Repro: the `hello` `.card` - `box-shadow` + `opacity` on hover leaves a
//! shadow ghost. Checks the incremental-repaint damage rect against the real
//! box-shadow ink extent (using the DirectWrite measurer, same as the window).

// the Windows host's DirectWrite measurer (ADR-0237)
#![cfg(windows)]

use rwg_dom::StateKind;
use rwg_engine::Document;
use rwg_geom::{Point, Size};

#[test]
fn card_hover_damage_covers_the_box_shadow() {
    let mut d = Document::new();
    d.set_viewport(Size::new(600.0, 400.0));
    d.load_html(
        "<style>body{margin:0;font-family:system-ui;padding:24px}\
         .row{display:flex;gap:12px}\
         .card{flex:1 1 auto;background-color:#fff;border:1px solid #d0d7de;\
               border-radius:10px;padding:16px;\
               box-shadow:0 2px 6px 0 rgba(0,0,0,0.10)}\
         .card:hover{border-color:#0969da;background-color:#f6faff;opacity:0.5}</style>\
         <div class=row>\
           <div class=card id=a><b>Layout</b><br>taffy flex + block</div>\
           <div class=card id=b><b>Style</b><br>hand-rolled CSS cascade</div>\
           <div class=card id=c><b>Paint</b><br>display list to D2D</div>\
         </div>",
    );
    let mut mm = rwg_text::default_engine();
    d.pump(mm.as_mut());

    let b = d.query("#b").unwrap();
    let bb = d.box_of(b).unwrap();
    eprintln!("card #b border_box = {bb:?}");

    // hover, then un-hover (both are paint-only -> incremental)
    for (label, on) in [("hover", true), ("unhover", false)] {
        d.set_state(b, StateKind::Hover, on);
        let stats = d.pump_timed(mm.as_mut());
        match stats.damage {
            Some(dmg) => {
                eprintln!("{label}: damage = {dmg:?}  (border_box {bb:?})");
                // shadow: 0 2px 6px 0 -> reaches ~+8px below, ~+6px sides.
                assert!(
                    dmg.bottom() >= bb.bottom() + 7.0,
                    "{label}: damage {dmg:?} doesn't reach the box-shadow below {bb:?}"
                );
                assert!(
                    dmg.right() >= bb.right() + 5.0 && dmg.x <= bb.x - 5.0,
                    "{label}: damage {dmg:?} doesn't reach the box-shadow sides of {bb:?}"
                );
            }
            None => eprintln!("{label}: full repaint (damage None)"),
        }
    }

    // and a plain move-style re-hover (a->b) so both cards are paint roots
    d.set_state(b, StateKind::Hover, false);
    d.pump_timed(mm.as_mut());
    let a = d.query("#a").unwrap();
    d.set_state(a, StateKind::Hover, true);
    d.set_state(b, StateKind::Hover, false);
    let stats = d.pump_timed(mm.as_mut());
    if let Some(dmg) = stats.damage {
        let ab = d.box_of(a).unwrap();
        eprintln!("a<-b move: damage = {dmg:?}");
        assert!(
            dmg.bottom() >= ab.bottom() + 7.0,
            "move: damage {dmg:?} doesn't reach #a's box-shadow below {ab:?}"
        );
    }

    // the pointer path in a real window sets `:hover` on the whole chain
    // (`.card` *and* its `.row` / `body` ancestors), so the coalesced restyle
    // root is the ancestor, not the card. Its own border box stops at the row
    // bottom - the damage must still stretch down over the card's shadow.
    d.set_state(b, StateKind::Hover, false);
    d.pump_timed(mm.as_mut());
    let row = d.query(".row").unwrap();
    d.set_state(row, StateKind::Hover, true);
    d.set_state(b, StateKind::Hover, true);
    let stats = d.pump_timed(mm.as_mut());
    match stats.damage {
        Some(dmg) => {
            eprintln!("chain hover: damage = {dmg:?}  (card #b {bb:?})");
            assert!(
                dmg.bottom() >= bb.bottom() + 7.0,
                "chain hover: damage {dmg:?} misses #b's box-shadow below {bb:?}"
            );
        }
        None => panic!("chain hover went full repaint - expected incremental"),
    }
    d.set_state(row, StateKind::Hover, false);
    d.set_state(b, StateKind::Hover, false);
    d.pump_timed(mm.as_mut());

    // the crux: after a hover toggle through the incremental splice, the
    // display list must be byte-identical to a full rebuild - a stale
    // BoxShadow / PushOpacity would render a ghost.
    d.set_state(a, StateKind::Hover, false);
    d.pump_timed(mm.as_mut());
    d.set_state(b, StateKind::Hover, true);
    d.pump_timed(mm.as_mut());
    let incremental: Vec<_> = d.display_list().iter().cloned().collect();
    d.repaint_full();
    let full: Vec<_> = d.display_list().iter().cloned().collect();
    assert_eq!(
        incremental, full,
        "incremental splice with box-shadow + opacity diverged from a full rebuild"
    );
    let _ = Point::ZERO;
}
