//! Shared between `main.rs` (the windowed example) and `tests/smoke.rs` (the
//! headless one): the `app://` asset bundle and the gallery markup.

pub mod assets;

pub const PAGE: &str = include_str!("page.html");
