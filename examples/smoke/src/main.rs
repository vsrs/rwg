//! The page `cargo run -p xtask -- gui-smoke` drives in a real window.
//!
//! Every interactive element sits at a fixed position (in DIPs, from the
//! client area's top-left), so the driver can aim real mouse input at it
//! without reading the layout. The constants below are the contract with
//! `xtask/src/gui_smoke.rs` - change both together. What happened is
//! reported on stdout as `SMOKE <event> <detail>` lines.

/// Height of the custom title strip; the page body starts below it.
pub const TITLE_H: f32 = 36.0;
/// Width of each caption button (minimize / maximize / close, right-aligned).
pub const CAPTION_BTN_W: f32 = 46.0;

const PAGE: &str = include_str!("page.html");

fn main() {
    rwg::Window::builder()
        .size(640.0, 400.0)
        .html(PAGE)
        .on_ready(|_, doc: &mut rwg::Document| {
            let sel = doc.query("#sel").expect("#sel");
            for kind in [
                rwg::events::EventKind::BeforePopup,
                rwg::events::EventKind::PopupOpened,
                rwg::events::EventKind::PopupClosed,
            ] {
                doc.on(sel, kind, move |_, _| {
                    println!("SMOKE popup {}", kind.as_str())
                });
            }
            doc.on(sel, rwg::events::EventKind::Change, move |ctx, _| {
                let v = ctx.dom().get_attribute(sel, "value").unwrap_or("");
                println!("SMOKE change {v}");
            });
            let btn = doc.query("#btn").expect("#btn");
            let clicks = std::rc::Rc::new(std::cell::Cell::new(0));
            let click_count = clicks.clone();
            doc.on(btn, rwg::events::EventKind::Click, move |_, _| {
                click_count.set(click_count.get() + 1);
                println!("SMOKE click btn");
            });
            for kind in [
                rwg::events::EventKind::MouseDown,
                rwg::events::EventKind::MouseUp,
            ] {
                let clicks = clicks.clone();
                doc.on(btn, kind, move |_, event| {
                    if let Some(mouse) = event.mouse()
                        && mouse.button == rwg::events::MouseButton::Right
                    {
                        println!(
                            "SMOKE right {} {:.0} {:.0} clicks={}",
                            kind.as_str(),
                            mouse.pos.x,
                            mouse.pos.y,
                            clicks.get()
                        );
                    }
                });
            }
            println!("SMOKE ready");
        })
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
