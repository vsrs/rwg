//! `app://` - an in-process virtual scheme for host-bundled assets
//! (build-time-embedded files, a packed archive, whatever the host wants).
//! Never auto-registered by [`crate::ResourceLoaderBuilder::build`] - there
//! is no sensible default bundle - always explicit via
//! `ResourceLoaderBuilder::register(AppSchemeHandler::new(assets))`.

use std::sync::Arc;

use crate::{ErrorCode, LoadError, Response, SchemeHandler, Url};

/// A host-provided bundle of `app://` resources. `path` is the URL path with
/// the leading `/` stripped (`app:///main.css` -> `"main.css"`). Kept as a
/// trait rather than a concrete map so a host can back it with anything -
/// embedded bytes, a packed archive opened at startup, its own resource
/// system.
pub trait AppAssets: Send + Sync {
    fn get(&self, path: &str) -> Option<Response>;
}

/// A shared bundle is a bundle.
impl<T: AppAssets + ?Sized> AppAssets for Arc<T> {
    fn get(&self, path: &str) -> Option<Response> {
        (**self).get(path)
    }
}

/// Serves an [`AppAssets`] bundle under `app://`, or other schemes
/// ([`with_schemes`](Self::with_schemes)).
pub struct AppSchemeHandler {
    schemes: Vec<&'static str>,
    assets: Arc<dyn AppAssets>,
}

impl AppSchemeHandler {
    pub fn new(assets: impl AppAssets + 'static) -> Self {
        AppSchemeHandler {
            schemes: vec!["app"],
            assets: Arc::new(assets),
        }
    }

    /// Serve the bundle under these schemes instead of `app`
    /// (`["theme"]` for `theme:///dark.css`).
    pub fn with_schemes(mut self, schemes: impl IntoIterator<Item = &'static str>) -> Self {
        self.schemes = schemes.into_iter().collect();
        self
    }
}

impl SchemeHandler for AppSchemeHandler {
    fn schemes(&self) -> &[&str] {
        &self.schemes
    }

    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        let path = url.path().trim_start_matches('/');
        self.assets.get(path).ok_or_else(|| LoadError {
            code: ErrorCode::NotFound,
            message: format!("{}://{path}", url.scheme()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct MapAssets(HashMap<&'static str, &'static [u8]>);
    impl AppAssets for MapAssets {
        fn get(&self, path: &str) -> Option<Response> {
            self.0
                .get(path)
                .map(|bytes| Response::new(bytes.to_vec(), None))
        }
    }

    #[test]
    fn resolves_a_known_path_and_strips_the_leading_slash() {
        let mut m = HashMap::new();
        m.insert("main.css", &b"body{}"[..]);
        let handler = AppSchemeHandler::new(MapAssets(m));
        let resp = handler
            .get(&Url::parse("app:///main.css").unwrap())
            .unwrap();
        assert_eq!(resp.bytes, b"body{}");
    }

    #[test]
    fn an_unknown_path_is_not_found() {
        let handler = AppSchemeHandler::new(MapAssets(HashMap::new()));
        let err = handler
            .get(&Url::parse("app:///missing.css").unwrap())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);
    }

    #[test]
    fn a_bundle_serves_app_or_the_schemes_it_is_given() {
        let app = AppSchemeHandler::new(MapAssets(HashMap::new()));
        assert_eq!(app.schemes(), ["app"]);
        let themes =
            AppSchemeHandler::new(MapAssets(HashMap::new())).with_schemes(["theme", "skin"]);
        assert_eq!(themes.schemes(), ["theme", "skin"]);
        let err = themes
            .get(&Url::parse("skin:///dark.css").unwrap())
            .unwrap_err();
        assert_eq!(err.message, "skin://dark.css");
    }
}
