//! The [`HttpClient`] trait - a minimal blocking HTTP transport - and
//! [`HttpSchemeHandler`], the [`SchemeHandler`] for `http` / `https` built on
//! top of it.

use std::io::Read;
use std::sync::Arc;

use crate::{CachePolicy, ErrorCode, LoadError, Response, Revalidated, SchemeHandler, Url};

/// A blocking HTTP response body as a stream. Read on the thread that called
/// [`HttpClient::request_streamed`] - it never crosses a thread boundary in
/// the current design, so no `Send` bound is needed (and none is required by
/// a lifetime either: implementations hand back an owned, `'static` reader).
pub type BodyReader = Box<dyn Read>;

/// A minimal blocking HTTP transport - the thing [`HttpSchemeHandler`] rides
/// on. Split out from [`SchemeHandler`] so it's independently swappable (the
/// built-in `UreqClient` (feature `scheme-http`), a host's own client with auth / proxy, or
/// a test double - see [`crate::testing::MockHttpClient`]) and so a future
/// `fetch()`-style API can reuse it for more than "load one resource".
///
/// `request_streamed` is the only method an implementation must provide;
/// `request` (buffered bytes) and `request_string` (text, both ways) are
/// built on it.
pub trait HttpClient: Send + Sync {
    /// Primitive: the response body as a stream.
    fn request_streamed(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Result<http::Response<BodyReader>, LoadError>;

    /// Buffered bytes - the common case (background-image, `<img>`, most
    /// resources small enough not to care).
    fn request(&self, req: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, LoadError> {
        let resp = self.request_streamed(req)?;
        let (parts, mut body) = resp.into_parts();
        let mut buf = Vec::new();
        body.read_to_end(&mut buf).map_err(LoadError::from_io)?;
        Ok(http::Response::from_parts(parts, buf))
    }

    /// Text, on both sides of the wire. Strict UTF-8: a body that isn't valid
    /// UTF-8 is `ErrorCode::InvalidUtf8`, not a lossy replacement - a server
    /// answering a text request with garbage bytes deserves an explicit
    /// error, not silently corrupted data.
    fn request_string(
        &self,
        req: http::Request<String>,
    ) -> Result<http::Response<String>, LoadError> {
        let resp = self.request(req.map(String::into_bytes))?;
        let (parts, buf) = resp.into_parts();
        let text = String::from_utf8(buf).map_err(|e| LoadError {
            code: ErrorCode::InvalidUtf8,
            message: format!("response body is not valid UTF-8: {e}"),
        })?;
        Ok(http::Response::from_parts(parts, text))
    }
}

/// A shared client is a client: one serves `http` and `https`.
impl<T: HttpClient + ?Sized> HttpClient for Arc<T> {
    fn request_streamed(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Result<http::Response<BodyReader>, LoadError> {
        (**self).request_streamed(req)
    }
    fn request(&self, req: http::Request<Vec<u8>>) -> Result<http::Response<Vec<u8>>, LoadError> {
        (**self).request(req)
    }
    fn request_string(
        &self,
        req: http::Request<String>,
    ) -> Result<http::Response<String>, LoadError> {
        (**self).request_string(req)
    }
}

/// `SchemeHandler` for `http` / `https`, riding on an [`HttpClient`].
pub struct HttpSchemeHandler {
    /// `http` and `https` unless told otherwise
    schemes: Vec<&'static str>,
    client: Arc<dyn HttpClient>,
    /// Refuse to buffer a response body past this many bytes - a
    /// `background-image: url(...)` pointing at a huge file shouldn't be
    /// able to OOM the process. `None` = unbounded.
    max_bytes: Option<usize>,
}

/// Default cap on a resource body: generous for any image/font/stylesheet a
/// page would legitimately use, small enough to bound worst-case memory use
/// per in-flight load.
const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;

impl HttpSchemeHandler {
    /// A handler for `http` and `https`.
    pub fn new(client: impl HttpClient + 'static) -> Self {
        HttpSchemeHandler {
            schemes: vec!["http", "https"],
            client: Arc::new(client),
            max_bytes: Some(DEFAULT_MAX_BYTES),
        }
    }

    /// Serve these schemes instead (`["https"]`: no plain HTTP).
    pub fn with_schemes(mut self, schemes: impl IntoIterator<Item = &'static str>) -> Self {
        self.schemes = schemes.into_iter().collect();
        self
    }

    pub fn with_max_bytes(mut self, max_bytes: Option<usize>) -> Self {
        self.max_bytes = max_bytes;
        self
    }
}

impl SchemeHandler for HttpSchemeHandler {
    fn schemes(&self) -> &[&str] {
        &self.schemes
    }

    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        match self.fetch(url, None)? {
            Revalidated::Modified(resp) => Ok(resp),
            // an unconditional request has no 304 to answer
            Revalidated::NotModified(_) => Err(LoadError {
                code: ErrorCode::Http(http::StatusCode::NOT_MODIFIED),
                message: "304 to an unconditional request".into(),
            }),
        }
    }

    /// A conditional GET with the validators `cached` has (ADR-0227); a
    /// plain one without any.
    fn revalidate(&self, url: &Url, cached: &CachePolicy) -> Result<Revalidated, LoadError> {
        self.fetch(url, Some(cached))
    }
}

impl HttpSchemeHandler {
    /// GET `url` - conditionally on `cached`'s validators, if any: `304`
    /// is [`Revalidated::NotModified`] with the 304's rules (validators it
    /// leaves out kept from `cached`).
    fn fetch(&self, url: &Url, cached: Option<&CachePolicy>) -> Result<Revalidated, LoadError> {
        let uri: http::Uri = url.as_str().parse().map_err(|e| LoadError {
            code: ErrorCode::Io,
            message: format!("invalid URI {url}: {e}"),
        })?;
        let mut req = http::Request::builder().method(http::Method::GET).uri(uri);
        if let Some(c) = cached {
            if let Some(etag) = &c.etag {
                req = req.header(http::header::IF_NONE_MATCH, etag.as_str());
            }
            if let Some(lm) = &c.last_modified {
                req = req.header(http::header::IF_MODIFIED_SINCE, lm.as_str());
            }
        }
        let req = req.body(Vec::new()).map_err(|e| LoadError {
            code: ErrorCode::Io,
            message: format!("request for {url}: {e}"),
        })?;

        let resp = self.client.request_streamed(req)?;
        let status = resp.status();
        let now = std::time::SystemTime::now();
        if status == http::StatusCode::NOT_MODIFIED
            && let Some(c) = cached
        {
            let mut rules = CachePolicy::from_headers(resp.headers(), now);
            rules.etag = rules.etag.or_else(|| c.etag.clone());
            rules.last_modified = rules.last_modified.or_else(|| c.last_modified.clone());
            return Ok(Revalidated::NotModified(rules));
        }
        if !status.is_success() {
            return Err(LoadError {
                code: ErrorCode::Http(status),
                message: status.to_string(),
            });
        }
        let content_type = resp
            .headers()
            .get(http::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let cache = CachePolicy::from_headers(resp.headers(), now);

        let (_, body) = resp.into_parts();
        let bytes = read_capped(body, self.max_bytes)?;
        Ok(Revalidated::Modified(Response {
            bytes,
            content_type,
            cache,
        }))
    }
}

fn read_capped(mut body: BodyReader, max_bytes: Option<usize>) -> Result<Vec<u8>, LoadError> {
    let mut buf = Vec::new();
    match max_bytes {
        None => {
            body.read_to_end(&mut buf).map_err(LoadError::from_io)?;
        }
        Some(limit) => {
            // read one byte past the limit so we can tell "exactly at the
            // limit" apart from "over it" without a second round-trip
            let mut limited = body.take(limit as u64 + 1);
            limited.read_to_end(&mut buf).map_err(LoadError::from_io)?;
            if buf.len() > limit {
                return Err(LoadError {
                    code: ErrorCode::Io,
                    message: format!("response body exceeds the {limit}-byte limit"),
                });
            }
        }
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MockHttpClient;

    fn get(uri: &str) -> http::Request<Vec<u8>> {
        http::Request::builder().uri(uri).body(Vec::new()).unwrap()
    }

    #[test]
    fn request_reads_the_stream_to_the_end() {
        let client = MockHttpClient::new().with("http://x/ok", 200, b"hello".to_vec());
        let resp = client.request(get("http://x/ok")).unwrap();
        assert_eq!(resp.into_body(), b"hello");
    }

    #[test]
    fn request_string_round_trips_utf8() {
        let client = MockHttpClient::new().with("http://x/text", 200, "héllo".as_bytes().to_vec());
        let req = http::Request::builder()
            .uri("http://x/text")
            .body(String::new())
            .unwrap();
        let resp = client.request_string(req).unwrap();
        assert_eq!(resp.into_body(), "héllo");
    }

    #[test]
    fn request_string_rejects_invalid_utf8() {
        let client = MockHttpClient::new().with("http://x/bad", 200, vec![0xff, 0xfe]);
        let req = http::Request::builder()
            .uri("http://x/bad")
            .body(String::new())
            .unwrap();
        let err = client.request_string(req).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidUtf8);
    }

    #[test]
    fn scheme_handler_maps_non_2xx_to_an_http_error() {
        let client = Arc::new(MockHttpClient::new().with("http://x/missing", 404, Vec::new()));
        let handler = HttpSchemeHandler::new(client);
        let err = handler
            .get(&Url::parse("http://x/missing").unwrap())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Http(http::StatusCode::NOT_FOUND));
    }

    #[test]
    fn scheme_handler_reads_content_type_and_body() {
        let client = Arc::new(MockHttpClient::new().with_content_type(
            "http://x/img",
            200,
            b"\x89PNG".to_vec(),
            "image/png",
        ));
        let handler = HttpSchemeHandler::new(client);
        let resp = handler.get(&Url::parse("http://x/img").unwrap()).unwrap();
        assert_eq!(resp.bytes, b"\x89PNG");
        assert_eq!(resp.content_type.as_deref(), Some("image/png"));
    }

    #[test]
    fn scheme_handler_rejects_a_body_over_the_configured_cap() {
        let client = Arc::new(MockHttpClient::new().with("http://x/big", 200, vec![0u8; 1024]));
        let handler = HttpSchemeHandler::new(client).with_max_bytes(Some(16));
        let err = handler
            .get(&Url::parse("http://x/big").unwrap())
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Io);
    }

    /// Caching rules come from the response's headers; a revalidation
    /// sends its `ETag` back as `If-None-Match`: unchanged is
    /// `NotModified` with the new rules, changed the new response; with no
    /// validators it's a plain GET (ADR-0227).
    #[test]
    fn scheme_handler_reads_caching_rules_and_revalidates() {
        let etagged = |etag: &str, body: &str| {
            (
                body.as_bytes().to_vec(),
                vec![
                    ("cache-control".to_string(), "max-age=60".to_string()),
                    ("etag".to_string(), etag.to_string()),
                ],
            )
        };
        let (body, headers) = etagged("\"v1\"", "one");
        let client = Arc::new(MockHttpClient::new().with_headers("http://x/a", 200, body, headers));
        let handler = HttpSchemeHandler::new(client.clone());
        let url = Url::parse("http://x/a").unwrap();
        let resp = handler.get(&url).unwrap();
        assert_eq!(
            resp.cache.fresh_for,
            Some(std::time::Duration::from_secs(60))
        );
        assert_eq!(resp.cache.etag.as_deref(), Some("\"v1\""));

        match handler.revalidate(&url, &resp.cache).unwrap() {
            Revalidated::NotModified(rules) => {
                assert_eq!(rules.etag.as_deref(), Some("\"v1\""));
            }
            other => panic!("{other:?}"),
        }
        let (body, headers) = etagged("\"v2\"", "two");
        client.set("http://x/a", 200, body, headers);
        match handler.revalidate(&url, &resp.cache).unwrap() {
            Revalidated::Modified(r) => {
                assert_eq!(r.bytes, b"two");
                assert_eq!(r.cache.etag.as_deref(), Some("\"v2\""));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            client.requests_if_none_match(),
            [
                ("http://x/a".to_string(), None),
                ("http://x/a".to_string(), Some("\"v1\"".to_string())),
                ("http://x/a".to_string(), Some("\"v1\"".to_string())),
            ]
        );
        // nothing to validate with: a plain GET
        let plain = handler.revalidate(&url, &CachePolicy::default()).unwrap();
        assert!(matches!(plain, Revalidated::Modified(_)));
        assert_eq!(client.requests_if_none_match().last().unwrap().1, None);
    }
}
