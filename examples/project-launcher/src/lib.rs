//! A compact project launcher used by the book's home page.

/// The complete page shared by the native runner and headless tests.
pub const PAGE: &str = include_str!("page.html");

/// Load and settle the launcher without creating a native window.
pub fn document() -> rwg::Document {
    let mut document = rwg::Document::new();
    document.set_viewport(rwg::Size::new(820.0, 500.0));
    document.load_html(PAGE);
    for _ in 0..4 {
        document.pump(&mut rwg::CrudeText);
    }
    document
}
