//! The site's pictures where a caption lines up with the box beside it,
//! live (ADR-0269): `html/images` (an icon on a line, `vertical-align:
//! cap-middle`), `html/fieldset` (checkboxes, radios and a text field in
//! baseline-aligned flex rows) and `css/states`, straight from
//! `site/samples` with its `_shot.css`.
//!
//!   cargo run -p rwg-example-captions             # follows the system
//!   cargo run -p rwg-example-captions -- dark     # or: light

use rwg::resources::{AppAssets, AppSchemeHandler, Response};

const SHOT_CSS: &str = include_str!("../../../site/samples/_shot.css");
const SAMPLES: &[(&str, &str)] = &[
    (
        "images",
        include_str!("../../../site/samples/html/images.html"),
    ),
    (
        "fieldset",
        include_str!("../../../site/samples/html/fieldset.html"),
    ),
    (
        "states",
        include_str!("../../../site/samples/css/states.html"),
    ),
];

const ASSETS: &[(&str, &[u8])] = &[
    (
        "meadow.png",
        include_bytes!("../../../site/samples/assets/meadow.png"),
    ),
    (
        "avatar.png",
        include_bytes!("../../../site/samples/assets/avatar.png"),
    ),
    (
        "ok.png",
        include_bytes!("../../../site/samples/assets/ok.png"),
    ),
];

/// The samples' `app:///` images.
struct SampleAssets;

impl AppAssets for SampleAssets {
    fn get(&self, path: &str) -> Option<Response> {
        let path = path.trim_start_matches('/');
        ASSETS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Response::new(bytes.to_vec(), Some("image/png".to_owned())))
    }
}

/// One sample, its `#shot` renamed so that they all fit on one page.
fn sample(name: &str, src: &str) -> String {
    let body = src.split_once("-->").map_or(src, |(_, b)| b);
    body.replace("#shot", &format!("#{name}"))
        .replace("id=\"shot\"", &format!("id=\"{name}\""))
}

/// `theme`: `light` / `dark` fixes the controls' (`color-scheme`) and
/// the page's colours, which `_shot.css` and the samples pick by
/// `prefers-color-scheme`.
fn page(theme: Option<&str>) -> String {
    let mut body = String::new();
    for (name, src) in SAMPLES {
        body.push_str(&format!(
            include_str!("html/section.html"),
            sample(name, src),
            name = name
        ));
    }
    let page = format!(
        include_str!("html/page.html"),
        SHOT_CSS = SHOT_CSS,
        body = body
    );
    match theme {
        Some(t @ ("light" | "dark")) => {
            let media = if t == "dark" {
                "@media all"
            } else {
                "@media not all"
            };
            page.replace("@media (prefers-color-scheme: dark)", media)
                + &format!(include_str!("html/color-scheme.html"), t = t)
        }
        _ => page,
    }
}

fn main() {
    rwg::register_scheme(AppSchemeHandler::new(SampleAssets));
    let theme = std::env::args().nth(1);
    rwg::Window::builder()
        .title("rwg - captions")
        .size(700.0, 1100.0)
        .html(page(theme.as_deref()))
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
