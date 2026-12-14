use super::*;
use rwg_dom::StateKind;
use rwg_gfx::DrawCmd;

mod document_assets;
mod drop_features;
mod feature_erasure;
mod gif_images;
mod layout_reorder;
#[cfg(feature = "table")]
mod table;
#[cfg(feature = "tree")]
mod tree;
mod webp_images;

fn m() -> impl TextMeasure {
    rwg_layout::CrudeText
}

/// The painted text of `text`: its colour, x and underline.
fn painted_text(doc: &Document, text: &str) -> Option<(rwg_value::Color, f32, bool)> {
    doc.display_list().cmds().iter().find_map(|c| match c {
        DrawCmd::Text { run, origin, .. } if &*run.text == text => {
            Some((run.color, origin.x, run.underline))
        }
        _ => None,
    })
}

// --- hit-testing mirrors paint ---------------------------------------

fn hit_doc(html: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(400.0, 300.0));
    doc.load_html(html);
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

fn id_at(doc: &Document, x: f32, y: f32) -> Option<String> {
    let n = doc.hit_test(Point::new(x, y))?;
    doc.dom().get_attribute(n, "id").map(str::to_string)
}

/// `damage` must cover `r` (a `None` damage - a full repaint - would too,
/// but these scenarios are paint-only, so it has to be incremental).
fn assert_damage_covers(damage: Option<Rect>, r: Rect) {
    let d = damage.expect("a paint-only change repaints incrementally");
    assert!(
        d.x <= r.x && d.y <= r.y && d.right() >= r.right() && d.bottom() >= r.bottom(),
        "damage {d:?} doesn't cover {r:?}"
    );
}

fn click(doc: &mut Document, sel: &str) {
    let n = doc.query(sel).unwrap();
    let b = doc.box_of(n).unwrap();
    let p = Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0);
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
}

fn alt() -> Modifiers {
    Modifiers {
        alt: true,
        ..Modifiers::default()
    }
}

/// Alt+key on an access key: true when the engine took it.
fn press(doc: &mut Document, key: impl Into<Key>, code: Code, mods: Modifiers) -> bool {
    let key = key.into();
    doc.key_down(key.clone(), code, mods, false);
    doc.key_up(key, code, mods);
    doc.last_key_default_prevented()
}

fn click_at(doc: &mut Document, p: Point) {
    doc.pointer_moved(p, Modifiers::default(), 0);
    doc.pointer_down(p, MouseButton::Left, Modifiers::default());
    doc.pointer_up(p, MouseButton::Left, Modifiers::default());
}

/// A point inside `sel`'s box, `dx` from its left edge.
fn at(doc: &Document, sel: &str, dx: f32) -> Point {
    let b = doc.box_of(doc.query(sel).unwrap()).unwrap();
    Point::new(b.x + dx, b.y + b.h / 2.0)
}

// --- CSS transitions (ADR-0094) ---------------------------------------------

/// A document on a hand-driven clock, styled by `css`.
fn transition_doc(css: &str, body: &str) -> Document {
    let mut doc = Document::new();
    doc.set_viewport(Size::new(300.0, 200.0));
    doc.set_animation_time(0.0);
    doc.load_html(&format!("<style>{css}</style>{body}"));
    let mut mm = m();
    doc.pump(&mut mm);
    doc
}

fn frame(doc: &mut Document, ms: f64) {
    doc.set_animation_time(ms);
    let mut mm = m();
    doc.pump(&mut mm);
}

fn opacity(doc: &Document, id: &str) -> f32 {
    doc.computed_style(doc.query(id).unwrap()).unwrap().opacity
}

// --- view transitions (ADR-0098) ----------------------------------------------

fn fills(doc: &Document) -> Vec<(u8, u8, u8)> {
    doc.display_list()
        .cmds()
        .iter()
        .filter_map(|c| match c {
            DrawCmd::FillRect { color, .. } | DrawCmd::BackgroundRect { color, .. } => {
                Some((color.r, color.g, color.b))
            }
            _ => None,
        })
        .collect()
}

#[cfg(feature = "a11y")]
mod a11y;
mod animations;
mod api;
#[cfg(feature = "script")]
mod bytecode;
mod chrome;
#[cfg(feature = "script")]
mod component_lifecycle;
#[cfg(feature = "script")]
mod component_updates;
#[cfg(feature = "script")]
mod components;
mod controls;
mod css;
#[cfg(feature = "script")]
mod dataset_contract;
mod host;
mod layout;
mod layout_differential;
mod mutation;
mod page_teardown;
#[cfg(feature = "script")]
mod prelude_optimization;
mod repaint;
#[cfg(feature = "rtl")]
mod rtl;
mod script;
mod scroll_padding;
mod scrolling;
#[cfg(feature = "script")]
mod style_contract;
mod tooltips;
mod windows;
