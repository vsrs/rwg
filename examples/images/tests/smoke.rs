//! Headless smoke test for `src/page.html` - mount the gallery, pump until
//! every image has resolved, and check each card ends up the size ADR-0043's
//! intrinsic-sizing rules say it should. Keeps the windowed example honest
//! without a display.

use std::time::{Duration, Instant};

use rwg::gfx::DrawCmd;
use rwg::resources::AppSchemeHandler;
use rwg::{Document, Size};
use rwg_example_images::{PAGE, assets};

fn doc_with_gallery() -> Document {
    let app = AppSchemeHandler::new(assets::GalleryAssets);
    rwg::register_scheme(app);
    let mut doc = Document::new();
    doc.set_viewport(Size::new(900.0, 700.0));
    doc.load_html(PAGE);
    doc
}

/// Pump until `done` holds or 5s pass (real threads decode off the UI
/// thread - see ADR-0041/-0042).
fn settle_until(doc: &mut Document, done: impl Fn(&Document) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(doc) && Instant::now() < deadline {
        doc.pump(&mut rwg::CrudeText);
        std::thread::yield_now();
    }
}

#[test]
fn natural_size_images_take_their_decoded_dimensions() {
    let mut doc = doc_with_gallery();
    let red = doc.query("#natural-a img").unwrap();
    let blue = doc.query("#natural-b img").unwrap();

    settle_until(&mut doc, |d| {
        d.box_of(red).map(|b| (b.w, b.h)) == Some((60.0, 120.0))
            && d.box_of(blue).map(|b| (b.w, b.h)) == Some((160.0, 60.0))
    });

    assert_eq!(doc.box_of(red).map(|b| (b.w, b.h)), Some((60.0, 120.0)));
    assert_eq!(doc.box_of(blue).map(|b| (b.w, b.h)), Some((160.0, 60.0)));
}

#[test]
fn width_only_preserves_the_natural_aspect_ratio() {
    let mut doc = doc_with_gallery();
    let stripes = doc.query("#shrunk img").unwrap();

    // natural 80x80 (1:1); CSS sets width:40px only.
    settle_until(&mut doc, |d| {
        d.box_of(stripes).map(|b| (b.w, b.h)) == Some((40.0, 40.0))
    });
    assert_eq!(doc.box_of(stripes).map(|b| (b.w, b.h)), Some((40.0, 40.0)));
}

#[test]
fn explicit_width_and_height_stretch_without_preserving_aspect_ratio() {
    let mut doc = doc_with_gallery();
    let logo = doc.query("#stretched img").unwrap();

    // natural 48x48 (1:1); CSS sets both width:96px and height:48px, so
    // there's nothing to derive - it's exactly what was asked for, distorted
    // (`object-fit: fill`, ADR-0043).
    settle_until(&mut doc, |d| {
        d.box_of(logo).map(|b| (b.w, b.h)) == Some((96.0, 48.0))
    });
    assert_eq!(doc.box_of(logo).map(|b| (b.w, b.h)), Some((96.0, 48.0)));
}

#[test]
fn every_real_image_paints_stretched_and_the_background_tiles() {
    let mut doc = doc_with_gallery();
    let img_count = |d: &Document| {
        d.display_list()
            .cmds()
            .iter()
            .filter(|c| matches!(c, DrawCmd::Image { tile: false, .. }))
            .count()
    };
    settle_until(&mut doc, |d| img_count(d) >= 6);
    assert!(
        img_count(&doc) >= 6,
        "expected all 6 gallery <img>s to paint"
    );

    assert!(
        doc.display_list()
            .cmds()
            .iter()
            .any(|c| matches!(c, DrawCmd::BackgroundImage { tile: true, .. })),
        "expected the tiled background-image to paint"
    );
}

#[test]
fn a_missing_image_does_not_panic_or_grow_the_box() {
    let mut doc = doc_with_gallery();
    let missing = doc.query("#missing img").unwrap();
    // give the 404 time to settle - it never becomes `Ready`, so this just
    // pumps a few times and confirms nothing panics and the box never gets a
    // real (non-zero-height) size from a natural-size resolver that keeps
    // returning `None`.
    for _ in 0..5 {
        doc.pump(&mut rwg::CrudeText);
    }
    let b = doc.box_of(missing).unwrap();
    assert_eq!(b.h, 0.0, "a permanently-404 <img> should never gain height");
}
