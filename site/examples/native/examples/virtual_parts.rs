#[path = "../src/virtual_parts.rs"]
mod virtual_parts;

fn main() {
    virtual_parts::install();
    rwg::Window::builder()
        .title("Virtual parts")
        .html(include_str!("virtual_parts.html"))
        .size(420.0, 260.0)
        .open();
    rwg::run().unwrap();
}
