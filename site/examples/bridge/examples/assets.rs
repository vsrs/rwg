use rwg::{ErrorCode, LoadError, SchemeHandler, Url, resources::Response};

struct Assets;

impl SchemeHandler for Assets {
    fn schemes(&self) -> &[&str] {
        &["assets"]
    }

    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        match url.path() {
            "/theme.css" => Ok(Response::new(
                b"body { color: navy }".to_vec(),
                Some("text/css".into()),
            )),
            _ => Err(LoadError {
                code: ErrorCode::NotFound,
                message: format!("Unknown asset {url}"),
            }),
        }
    }
}

fn main() {
    rwg::register_scheme(Assets);
    let html = r#"<link rel="stylesheet" href="assets:///theme.css">
                  <p>This text uses the bundled stylesheet.</p>"#;
    rwg::run_window("Assets", html).unwrap();
}

#[test]
fn routes_known_and_missing_paths() {
    let css = Assets
        .get(&Url::parse("assets:///theme.css").unwrap())
        .unwrap();
    assert_eq!(css.bytes, b"body { color: navy }");
    let missing = Assets.get(&Url::parse("assets:///missing").unwrap());
    assert!(matches!(
        missing,
        Err(LoadError {
            code: ErrorCode::NotFound,
            ..
        })
    ));
}
