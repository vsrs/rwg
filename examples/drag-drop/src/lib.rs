//! Native receiving with the built-in handler. No bridge or file I/O.
pub fn open() -> rwg::Window {
    rwg::Window::builder()
        .html(include_str!("page.html"))
        .size(720.0, 660.0)
        .position(560, 140)
        .open()
}
