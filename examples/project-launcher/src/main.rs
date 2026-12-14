//! A small, readable application captured for the book's home page.
//!
//!   cargo run -p rwg-example-project-launcher

fn main() {
    rwg::Window::builder()
        .size(820.0, 500.0)
        .html(rwg_example_project_launcher::PAGE)
        .open();

    if let Err(error) = rwg::run() {
        eprintln!("error: {error:?}");
        std::process::exit(1);
    }
}
