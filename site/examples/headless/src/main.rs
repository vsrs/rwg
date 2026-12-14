//! Chapters 1.4 and 2.1: driving a document without a window.
//!
//!   cargo run -p rwg-docs-headless

use rwg::{Document, Size};

fn main() {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(800.0, 600.0));
    doc.load_html(
        "<style>#a{width:80px;height:30px;background-color:#0a0}</style><div id=a>x</div>",
    );
    let mut measure = rwg::CrudeText;
    let changed = doc.pump(&mut measure);

    let a = doc.query("#a").expect("the div");
    let rect = doc.box_of(a).expect("laid out");
    println!("pump changed: {changed}");
    println!("#a box: {}x{} at {},{}", rect.w, rect.h, rect.x, rect.y);
    println!("display list: {} commands", doc.display_list().len());

    assert_eq!(rect.w, 80.0);
}
