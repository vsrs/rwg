//! Prepared directories and individual JS files use the same app:// URLs.
use rwg::resources::{AppAssets, AppSchemeHandler, Response};

#[derive(rwg::Embed)]
#[folder = "$EXAMPLE_UI"]
pub struct Assets;

pub struct Bundle;
impl AppAssets for Bundle {
    fn get(&self, path: &str) -> Option<Response> {
        match path {
            "macro.js" => Some(rwg::include_js!("assets/single.js", script).into_response()),
            "forced.js" => {
                Some(rwg::include_js!("assets/single.js", script, bytecode = true).into_response())
            }
            "source.js" => {
                Some(rwg::include_js!("assets/single.js", script, bytecode = false).into_response())
            }
            "modules/counter.js" => {
                Some(rwg::include_js!("assets/modules/counter.js", module).into_response())
            }
            _ => Assets::get(path),
        }
    }
}

pub fn install() {
    rwg::register_scheme(AppSchemeHandler::new(Bundle));
}

pub fn open() -> rwg::Window {
    let page = Assets::get("page.html").unwrap();
    let html = std::str::from_utf8(&page.bytes).unwrap();
    rwg::Window::builder()
        .html(html)
        .base_url(rwg::Url::parse("app:///page.html").unwrap())
        .size(640.0, 360.0)
        .open()
}
