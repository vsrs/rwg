//! CSS-only native caption theme switching (ADR-0300).
//! F6/F7/F8 select light/dark/auto without moving input focus.
//! F9 opens a native dialog after the frame theme has already settled.
fn main() {
    let mode = if std::env::args().any(|a| a == "--system-light") {
        "system-light"
    } else if std::env::args().any(|a| a == "--system-dark") {
        "system-dark"
    } else {
        "system"
    };
    let initial = if std::env::args().any(|a| a == "--initial-dark") {
        "dark"
    } else if std::env::args().any(|a| a == "--initial-light") {
        "light"
    } else {
        "auto"
    };
    let modal = if std::env::args().any(|a| a == "--modal-only") {
        " modal-only"
    } else {
        ""
    };
    let page = include_str!("theme.html")
        .replace("type=\"system\"", &format!("type=\"{mode}\""))
        .replace(
            "CSS caption theme",
            &format!("CSS caption theme ({mode}) initial-{initial}{modal}"),
        )
        .replace("<html>", &format!("<html data-theme='{initial}'>"));
    rwg::Window::builder().size(800.0, 500.0).html(page).open();
    rwg::run().unwrap();
}
