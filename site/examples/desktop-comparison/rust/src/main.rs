//! Native Rust controller. Build separately from yards-js.
#[path = "../../shared/app.rs"]
mod app;
mod controller;

fn main() {
    app::run("Yards - rwg Rust", controller::bind);
}

#[cfg(test)]
#[path = "../../shared/tests.rs"]
mod tests;
