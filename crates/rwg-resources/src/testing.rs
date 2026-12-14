//! Test doubles: feed canned data through the real [`SchemeHandler`] /
//! [`HttpClient`] seams instead of touching a filesystem or network. Always
//! compiled (no feature gate, no extra deps) so downstream crates' tests
//! (e.g. `rwg-engine`'s future background-image loading) can depend on
//! `rwg-resources` for tests without pulling in `scheme-http`/`ureq`.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Mutex;

use crate::http_client::{BodyReader, HttpClient};
use crate::{ErrorCode, LoadError, Response, SchemeHandler, Url};

/// A [`SchemeHandler`] that serves canned [`Response`]s (or errors) from an
/// in-memory map keyed by the exact URL string. Register it for any scheme -
/// `file`, `app`, a custom one - to test [`crate::ResourceLoader`] routing or
/// a consumer's URL handling without touching a real filesystem.
///
/// ```
/// use rwg_resources::{ResourceLoaderBuilder, Url};
/// use rwg_resources::testing::StaticSchemeHandler;
/// use std::sync::Arc;
///
/// let handler = StaticSchemeHandler::new(["file"]).with("file:///a.png", b"\x89PNG".to_vec(), Some("image/png"));
/// let mut b = ResourceLoaderBuilder::new();
/// b.register(handler);
/// let loader = b.build();
///
/// let resp = loader.get(&Url::parse("file:///a.png").unwrap()).unwrap();
/// assert_eq!(resp.bytes, b"\x89PNG");
/// ```
pub struct StaticSchemeHandler {
    schemes: Vec<&'static str>,
    entries: HashMap<String, Result<Response, LoadError>>,
}

impl StaticSchemeHandler {
    /// An empty handler for `schemes` (`["app"]`).
    pub fn new(schemes: impl IntoIterator<Item = &'static str>) -> Self {
        StaticSchemeHandler {
            schemes: schemes.into_iter().collect(),
            entries: HashMap::new(),
        }
    }

    /// Serve `bytes` for an exact URL match.
    pub fn with(
        mut self,
        url: &str,
        bytes: impl Into<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Self {
        self.entries.insert(
            url.to_string(),
            Ok(Response::new(bytes, content_type.map(str::to_string))),
        );
        self
    }

    /// Fail an exact URL match with `error`.
    pub fn with_error(mut self, url: &str, error: LoadError) -> Self {
        self.entries.insert(url.to_string(), Err(error));
        self
    }
}

impl SchemeHandler for StaticSchemeHandler {
    fn schemes(&self) -> &[&str] {
        &self.schemes
    }

    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        self.entries.get(url.as_str()).cloned().unwrap_or_else(|| {
            Err(LoadError {
                code: ErrorCode::NotFound,
                message: url.to_string(),
            })
        })
    }
}

/// An [`HttpClient`] that serves canned responses from an in-memory map keyed
/// by the exact request URI, and records the requests it received - for
/// testing [`crate::HttpSchemeHandler`] or anything built on `HttpClient`
/// without a real network. `Mutex`-guarded so it stays usable from a worker
/// pool the same way a real client would be (`Arc<dyn HttpClient>`).
///
/// ```
/// use rwg_resources::testing::MockHttpClient;
/// use rwg_resources::HttpClient;
///
/// let client = MockHttpClient::new().with("http://x/ok", 200, b"hi".to_vec());
/// let req = http::Request::builder().uri("http://x/ok").body(Vec::new()).unwrap();
/// let resp = client.request(req).unwrap();
/// assert_eq!(resp.into_body(), b"hi");
/// assert_eq!(client.requests(), vec!["http://x/ok".to_string()]);
/// ```
///
/// A request whose `If-None-Match` is the response's `ETag` is answered
/// `304 Not Modified` with the response's headers, as a server would; a
/// response can be changed while the client is in use ([`set`](Self::set)).
#[derive(Default)]
pub struct MockHttpClient {
    responses: Mutex<HashMap<String, MockResponse>>,
    requests: Mutex<Vec<(String, Option<String>)>>,
}

struct MockResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl MockHttpClient {
    pub fn new() -> Self {
        Self::default()
    }

    /// Serve `status` + `body` (no extra headers) for an exact request URI.
    pub fn with(self, uri: &str, status: u16, body: impl Into<Vec<u8>>) -> Self {
        self.with_headers(uri, status, body, Vec::new())
    }

    /// Like [`with`](Self::with), also setting `Content-Type`.
    pub fn with_content_type(
        self,
        uri: &str,
        status: u16,
        body: impl Into<Vec<u8>>,
        content_type: &str,
    ) -> Self {
        self.with_headers(
            uri,
            status,
            body,
            vec![("content-type".to_string(), content_type.to_string())],
        )
    }

    /// Like [`with`](Self::with), with arbitrary extra headers.
    pub fn with_headers(
        self,
        uri: &str,
        status: u16,
        body: impl Into<Vec<u8>>,
        headers: Vec<(String, String)>,
    ) -> Self {
        self.set(uri, status, body, headers);
        self
    }

    /// Serve this instead from now on - the resource changed.
    pub fn set(
        &self,
        uri: &str,
        status: u16,
        body: impl Into<Vec<u8>>,
        headers: Vec<(String, String)>,
    ) {
        self.responses.lock().unwrap().insert(
            uri.to_string(),
            MockResponse {
                status,
                headers,
                body: body.into(),
            },
        );
    }

    /// The URIs requested so far, in order (including repeats).
    pub fn requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|(u, _)| u.clone())
            .collect()
    }

    /// The requests so far with the `If-None-Match` each sent, if any: the
    /// conditional ones.
    pub fn requests_if_none_match(&self) -> Vec<(String, Option<String>)> {
        self.requests.lock().unwrap().clone()
    }
}

impl HttpClient for MockHttpClient {
    fn request_streamed(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Result<http::Response<BodyReader>, LoadError> {
        let uri = req.uri().to_string();
        let if_none_match = req
            .headers()
            .get(http::header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        self.requests
            .lock()
            .unwrap()
            .push((uri.clone(), if_none_match.clone()));

        let responses = self.responses.lock().unwrap();
        let mock = responses.get(&uri).ok_or_else(|| LoadError {
            code: ErrorCode::NotFound,
            message: format!("no mock response registered for {uri}"),
        })?;
        let etag = mock
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("etag"))
            .map(|(_, v)| v.as_str());
        let not_modified = if_none_match.is_some() && if_none_match.as_deref() == etag;

        let status = if not_modified { 304 } else { mock.status };
        let mut builder = http::Response::builder().status(status);
        for (name, value) in &mock.headers {
            builder = builder.header(name, value);
        }
        let body = if not_modified {
            Vec::new()
        } else {
            mock.body.clone()
        };
        let body: BodyReader = Box::new(Cursor::new(body));
        builder.body(body).map_err(|e| LoadError {
            code: ErrorCode::Io,
            message: e.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_scheme_handler_serves_registered_urls_and_404s_the_rest() {
        let h =
            StaticSchemeHandler::new(["app"]).with("app:///a", b"x".to_vec(), Some("text/plain"));
        assert_eq!(h.get(&Url::parse("app:///a").unwrap()).unwrap().bytes, b"x");
        let err = h.get(&Url::parse("app:///b").unwrap()).unwrap_err();
        assert_eq!(err.code, ErrorCode::NotFound);
    }

    #[test]
    fn static_scheme_handler_can_serve_a_canned_error() {
        let h = StaticSchemeHandler::new(["app"]).with_error(
            "app:///denied",
            LoadError {
                code: ErrorCode::Forbidden,
                message: "no".into(),
            },
        );
        let err = h.get(&Url::parse("app:///denied").unwrap()).unwrap_err();
        assert_eq!(err.code, ErrorCode::Forbidden);
    }

    #[test]
    fn mock_http_client_records_requests_in_order() {
        let client = MockHttpClient::new().with("http://x/a", 200, b"a".to_vec());
        let req = |uri: &str| http::Request::builder().uri(uri).body(Vec::new()).unwrap();
        let _ = client.request(req("http://x/a"));
        let _ = client.request(req("http://x/a"));
        assert_eq!(client.requests(), vec!["http://x/a", "http://x/a"]);
    }

    #[test]
    fn mock_http_client_404s_an_unregistered_uri() {
        let client = MockHttpClient::new();
        let req = http::Request::builder()
            .uri("http://x/missing")
            .body(Vec::new())
            .unwrap();
        // `.unwrap_err()` needs `T: Debug`; `BodyReader` (`Box<dyn Read>`) isn't.
        let err = client.request_streamed(req).err().unwrap();
        assert_eq!(err.code, ErrorCode::NotFound);
    }
}
