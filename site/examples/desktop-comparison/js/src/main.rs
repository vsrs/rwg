//! QuickJS controller for the same document.
#[path = "../../shared/app.rs"]
mod app;

mod controller {
    pub fn bind(doc: &mut rwg::Document) {
        doc.eval_script(include_str!("controller.js"))
            .expect("controller");
    }
}

fn main() {
    app::run("Yards - rwg JS", controller::bind);
}

#[cfg(test)]
#[path = "../../shared/tests.rs"]
mod tests;
