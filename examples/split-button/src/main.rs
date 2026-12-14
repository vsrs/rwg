//! SplitButton menus and editable popup content (ADR-0288).

const PAGE: &str = include_str!("page.html");

fn main() {
    // An independent document for the native focus-restoration regression.
    // Open it first so the example remains the initial key window.
    if std::env::args().any(|arg| arg == "--gui-smoke") {
        rwg::Window::builder()
            .size(300.0, 160.0)
            .position(40, 80)
            .html("<title>Popup focus target</title><input id=other aria-label=Other autofocus>")
            .on_ready(|_, doc| {
                doc.set_focus(doc.query("#other"), true);
            })
            .open();
    }
    let page = if std::env::args().any(|arg| arg == "--gui-smoke-dark") {
        PAGE.replace("<html>", "<html style='color-scheme: dark'>")
    } else if std::env::args().any(|arg| arg == "--gui-smoke-light") {
        PAGE.replace("<html>", "<html style='color-scheme: light'>")
    } else {
        PAGE.to_owned()
    };
    if let Err(error) = rwg::run_window("rwg - SplitButton", &page) {
        eprintln!("error: {error:?}");
        std::process::exit(1);
    }
}
