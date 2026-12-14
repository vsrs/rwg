//! Two documents reuse the same external JS component and styles (ADR-0283).
use rwg::resources::{AppAssets, AppSchemeHandler, Response};

pub const MAIN: &str = include_str!("main.html");
pub const OTHER: &str = include_str!("other.html");
pub const MODULES: &str = include_str!("modules.html");

struct Assets;
impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        let (source, mime) = match path {
            "modules/main.js" => (include_str!("modules/main.js"), "text/javascript"),
            "modules/counter.js" => (include_str!("modules/counter.js"), "text/javascript"),
            "modules/labels.js" => (include_str!("modules/labels.js"), "text/javascript"),
            "shared/card.js" => (include_str!("shared/card.js"), "text/javascript"),
            "shared/lifecycle.js" => (include_str!("shared/lifecycle.js"), "text/javascript"),
            "shared/theme.css" => (include_str!("shared/theme.css"), "text/css"),
            "shared/palette.css" => (include_str!("shared/palette.css"), "text/css"),
            _ => return None,
        };
        Some(Response::new(
            source.as_bytes().to_vec(),
            Some(mime.to_string()),
        ))
    }
}

/// Register the resources before opening either document.
pub fn install() {
    rwg::register_scheme(AppSchemeHandler::new(Assets));
}

/// Open a page that shares its component files with the other page.
pub fn open(other: bool) -> rwg::Window {
    rwg::Window::builder()
        .base_url(rwg::Url::parse("app:///pages/main.html").unwrap())
        .html(if other { OTHER } else { MAIN })
        .size(660.0, 440.0)
        .open()
}

/// A module entry imports a JSX component and a shared helper without a bundler.
pub fn open_modules() -> rwg::Window {
    rwg::Window::builder()
        .base_url(rwg::Url::parse("app:///pages/modules.html").unwrap())
        .html(MODULES)
        .size(660.0, 440.0)
        .open()
}

/// Exercise native close requests with independent Rust and JS vetoes.
pub fn open_lifecycle() -> rwg::Window {
    use std::cell::Cell;
    use std::rc::Rc;
    let rust_veto = Rc::new(Cell::new(true));
    let setter = rust_veto.clone();
    rwg::Window::builder()
        .base_url(rwg::Url::parse("app:///pages/lifecycle.html").unwrap())
        .html(include_str!("lifecycle.html"))
        .size(680.0, 480.0)
        .expose("host.rustVeto", move |_, args| {
            setter.set(args.first().and_then(rwg::Value::as_bool).unwrap_or(false));
            Ok(rwg::Value::Undefined)
        })
        .on_close_requested(move |_, _| {
            eprintln!("LIFECYCLE rust request veto={}", rust_veto.get());
            !rust_veto.get()
        })
        .on_event(rwg::events::EventKind::DocumentUnload, |_, _| {
            eprintln!("LIFECYCLE rust unload")
        })
        .on_closed(|_| eprintln!("LIFECYCLE rust closed"))
        .open()
}
