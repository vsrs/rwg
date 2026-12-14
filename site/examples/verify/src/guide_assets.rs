use rwg::resources::{AppAssets, AppSchemeHandler, Response};

pub struct Assets;

impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        match path {
            // This repository fixture is embedded in the executable.
            "logo.png" => Some(Response::new(
                include_bytes!(
                    "../../../../examples/images/assets/red-tall.png"
                )
                .to_vec(),
                Some("image/png".to_owned()),
            )),
            _ => None,
        }
    }
}

/// Serve the bundle as `app:///...` to every document of this thread.
pub fn register() {
    let handler = AppSchemeHandler::new(Assets);
    rwg::register_scheme(handler);
}
