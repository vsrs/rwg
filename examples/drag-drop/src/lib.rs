//! Native file receiving and a local note source on Windows, macOS and X11.
pub fn open() -> rwg::Window {
    rwg::Window::builder()
        .html(include_str!("page.html"))
        .size(720.0, 660.0)
        .position(560, 140)
        .open()
}
