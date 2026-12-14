//! `background-image: url(...)` (ADR-0042) and `<img src>` (ADR-0043) in a
//! real window - PNG/JPEG/GIF/BMP served from host-bundled `app://`
//! assets, tiled backgrounds and one deliberately missing image. GIF
//! and WebP playback are enabled by default in this example.
//!
//!   cargo run -p rwg-example-images      # or: cargo run --bin images
//!   cargo run -p rwg-example-images --no-default-features  # static images
//!
//! The markup lives in `src/page.html` so `tests/smoke.rs` can drive it
//! headless; the asset bundle is `src/assets.rs`.

use rwg::resources::AppSchemeHandler;
use rwg_example_images::{PAGE, assets};

fn main() {
    let app = AppSchemeHandler::new(assets::GalleryAssets);
    rwg::register_scheme(app);
    rwg::Window::builder()
        .title("rwg - images")
        .html(PAGE)
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
