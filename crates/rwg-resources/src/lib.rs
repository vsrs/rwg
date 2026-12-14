//! `rwg-resources` - URL-scheme resource loading: `file://`, an in-process
//! `app://` (host-bundled virtual assets), and `http(s)://` behind the
//! `scheme-http` feature.
//!
//! Everything here is **blocking**. Running a load off the UI thread and
//! delivering the result back into `Document::pump` is the engine's job
//! (`rwg-engine`), not this crate's - `rwg-resources` has no opinion about
//! threads beyond requiring `Send + Sync` on anything shared across them.
//!
//! [`SchemeHandler`] resolves one scheme (`file`, `app`, `http`, `https`, or a
//! host-registered custom one) to a [`Response`]. [`ResourceLoaderBuilder`] /
//! [`ResourceLoader`] route a URL to the handler registered for its scheme:
//! configure via [`ResourceLoaderBuilder::register`], then
//! [`ResourceLoaderBuilder::build`] once (freezes into an immutable,
//! `Arc`-shareable [`ResourceLoader`]) - `file` / `http` / `https` get
//! built-in handlers there for any scheme the host didn't already register
//! itself; an explicit registration always wins.
//!
//! `http(s)://` support rides on the separate [`HttpClient`] trait, so the
//! transport is swappable (the built-in `UreqClient` with `scheme-http`, a host's own client
//! with auth/proxy, or a test double - see [`testing`]) independently of the
//! scheme-routing / `file://` / `app://` logic.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

mod app;
mod embedded;
pub use embedded::JsAsset;
#[cfg(feature = "rust-embed")]
pub use embedded::RustEmbedAssets;
#[doc(hidden)]
#[cfg(feature = "rust-embed")]
pub use rust_embed as __rust_embed;
mod cache;
// `file://` needs a filesystem path model (`Url::to_file_path`): not on
// `wasm32-unknown-unknown`, where the feature is a no-op.
#[cfg(all(feature = "scheme-file", any(unix, windows, target_os = "wasi")))]
mod file;
mod http_client;
#[cfg(feature = "scheme-http")]
mod ureq_client;

pub mod testing;

use std::collections::HashMap;
use std::sync::Arc;

// the `url` crate's own page (docs.rs), not a copy of it here
#[doc(no_inline)]
pub use url::Url;

pub use app::{AppAssets, AppSchemeHandler};
pub use cache::{CachePolicy, Revalidated, parse_http_date};

/// Host-trusted, versioned QuickJS script and module resource types.
pub const SCRIPT_BYTECODE_MIME: &str = "application/x-rwg-quickjs-script";
pub const MODULE_BYTECODE_MIME: &str = "application/x-rwg-quickjs-module";
#[cfg(all(feature = "scheme-file", any(unix, windows, target_os = "wasi")))]
pub use file::FileSchemeHandler;
pub use http_client::{BodyReader, HttpClient, HttpSchemeHandler};
#[cfg(feature = "scheme-http")]
pub use ureq_client::UreqClient;

/// A fetched resource: bytes + the content type the source reported (or
/// guessed), so the caller doesn't need to sniff, and how long it may be
/// reused (ADR-0227).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    /// HTTP's caching rules for it; the default (no rules) for anything
    /// else
    pub cache: CachePolicy,
}

impl Response {
    /// Bytecode from the application's trusted compiler, with a version header.
    pub fn script_bytecode(bytes: impl Into<Vec<u8>>) -> Self {
        Self::new(bytes, Some(SCRIPT_BYTECODE_MIME.into()))
    }

    /// Module bytecode from the application's trusted compiler.
    pub fn module_bytecode(bytes: impl Into<Vec<u8>>) -> Self {
        Self::new(bytes, Some(MODULE_BYTECODE_MIME.into()))
    }

    /// A response with no caching rules: kept and reused for as long as
    /// it's cached.
    pub fn new(bytes: impl Into<Vec<u8>>, content_type: Option<String>) -> Response {
        Response {
            bytes: bytes.into(),
            content_type,
            cache: CachePolicy::default(),
        }
    }
}

/// Why a load failed. Kept small and stable so it can cross a worker -> UI
/// boundary and, later, become a JS `Error` (`error.code` / `error.name`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError {
    pub code: ErrorCode,
    pub message: String,
}

impl LoadError {
    pub fn from_io(e: std::io::Error) -> Self {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => ErrorCode::NotFound,
            std::io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
            _ => ErrorCode::Io,
        };
        LoadError {
            code,
            message: e.to_string(),
        }
    }
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}
impl std::error::Error for LoadError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    NotFound,
    Forbidden,
    UnknownScheme,
    /// DNS / connect / TLS / timeout - a request that never got an HTTP
    /// response at all.
    Network,
    /// A well-formed HTTP response with a non-2xx status.
    Http(http::StatusCode),
    /// Any other filesystem / stream I/O failure.
    Io,
    /// A text request/response body was not valid UTF-8.
    InvalidUtf8,
}

/// One URL scheme's resolution logic - `file://`, `app://`, `http(s)://`, or
/// a host-registered custom scheme. Implementations must be safe to call from
/// a worker thread (`Send + Sync`); `get` itself is **blocking** - the caller
/// is responsible for running it off the UI thread.
pub trait SchemeHandler: Send + Sync {
    /// The URL schemes this handler serves (`["http", "https"]`, any case,
    /// no `:`) - what registering it routes to it.
    fn schemes(&self) -> &[&str];

    fn get(&self, url: &Url) -> Result<Response, LoadError>;

    /// Whether `url` changed since `cached` was received (ADR-0227): a
    /// conditional request where the scheme has one (HTTP's
    /// `If-None-Match` / `If-Modified-Since`). The default loads it again.
    fn revalidate(&self, url: &Url, cached: &CachePolicy) -> Result<Revalidated, LoadError> {
        let _ = cached;
        self.get(url).map(Revalidated::Modified)
    }
}

/// A shared handler is a handler: one instance can serve several schemes.
impl<T: SchemeHandler + ?Sized> SchemeHandler for Arc<T> {
    fn schemes(&self) -> &[&str] {
        (**self).schemes()
    }
    fn get(&self, url: &Url) -> Result<Response, LoadError> {
        (**self).get(url)
    }
    fn revalidate(&self, url: &Url, cached: &CachePolicy) -> Result<Revalidated, LoadError> {
        (**self).revalidate(url, cached)
    }
}

/// Configuration phase: register custom scheme handlers, then
/// [`build`](Self::build) once. Do this before the document loads any HTML -
/// building is synchronous and happens entirely on the thread setting up the
/// `Document`, so there is no "too late" race to guard against, only a call
/// order to follow.
#[derive(Clone, Default)]
pub struct ResourceLoaderBuilder {
    schemes: HashMap<String, Arc<dyn SchemeHandler>>,
}

impl ResourceLoaderBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `handler` for each of its [`SchemeHandler::schemes`].
    /// Registering a scheme twice keeps the last handler; either way it wins
    /// over a built-in default in [`build`](Self::build).
    pub fn register(&mut self, handler: impl SchemeHandler + 'static) -> &mut Self {
        let handler: Arc<dyn SchemeHandler> = Arc::new(handler);
        for scheme in handler.schemes() {
            self.schemes
                .insert(scheme.to_ascii_lowercase(), Arc::clone(&handler));
        }
        self
    }

    /// Fill in `file` (feature `scheme-file`) and `http` / `https` (feature
    /// `scheme-http`) for any of those schemes the host didn't register
    /// itself, then freeze into an immutable [`ResourceLoader`]. `app://` is
    /// never filled in here - there is no sensible default bundle.
    #[allow(unused_mut, reason = "mutated only when scheme-file/-http are on")]
    pub fn build(mut self) -> ResourceLoader {
        #[cfg(all(feature = "scheme-file", any(unix, windows, target_os = "wasi")))]
        self.schemes
            .entry("file".to_string())
            .or_insert_with(|| Arc::new(FileSchemeHandler) as Arc<dyn SchemeHandler>);

        #[cfg(feature = "scheme-http")]
        {
            // one handler for whichever of the two the host left
            let missing: Vec<&'static str> = ["http", "https"]
                .into_iter()
                .filter(|s| !self.schemes.contains_key(*s))
                .collect();
            if !missing.is_empty() {
                let http = HttpSchemeHandler::new(UreqClient::default()).with_schemes(missing);
                self.register(http);
            }
        }

        ResourceLoader {
            schemes: self.schemes,
        }
    }
}

/// Routes a URL to the [`SchemeHandler`] registered for its scheme.
/// Immutable and `Send + Sync` - share it as `Arc<ResourceLoader>` across a
/// worker pool; `get` is safe to call concurrently from multiple threads.
pub struct ResourceLoader {
    schemes: HashMap<String, Arc<dyn SchemeHandler>>,
}

impl ResourceLoader {
    /// Blocking; call off the UI thread.
    pub fn get(&self, url: &Url) -> Result<Response, LoadError> {
        match self.schemes.get(url.scheme()) {
            Some(handler) => handler.get(url),
            None => Err(LoadError {
                code: ErrorCode::UnknownScheme,
                message: url.scheme().to_string(),
            }),
        }
    }

    /// Whether `url` changed since `cached` was received
    /// ([`SchemeHandler::revalidate`]). Blocking; call off the UI thread.
    pub fn revalidate(&self, url: &Url, cached: &CachePolicy) -> Result<Revalidated, LoadError> {
        match self.schemes.get(url.scheme()) {
            Some(handler) => handler.revalidate(url, cached),
            None => Err(LoadError {
                code: ErrorCode::UnknownScheme,
                message: url.scheme().to_string(),
            }),
        }
    }

    /// Whether `scheme` has a registered handler (built-in or custom).
    pub fn supports(&self, scheme: &str) -> bool {
        self.schemes.contains_key(&scheme.to_ascii_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingHandler(&'static str, Arc<AtomicUsize>);
    impl SchemeHandler for CountingHandler {
        fn schemes(&self) -> &[&str] {
            std::slice::from_ref(&self.0)
        }
        fn get(&self, _url: &Url) -> Result<Response, LoadError> {
            self.1.fetch_add(1, Ordering::SeqCst);
            Ok(Response::new(b"custom".to_vec(), None))
        }
    }

    #[test]
    fn unknown_scheme_is_a_clear_error() {
        let loader = ResourceLoaderBuilder::new().build();
        let url = Url::parse("myapp://x").unwrap();
        let err = loader.get(&url).unwrap_err();
        assert_eq!(err.code, ErrorCode::UnknownScheme);
        assert_eq!(err.message, "myapp");
    }

    #[test]
    fn explicit_registration_wins_over_the_builtin_file_handler() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut b = ResourceLoaderBuilder::new();
        b.register(CountingHandler("file", calls.clone()));
        let loader = b.build();

        let url = Url::parse("file:///does/not/exist").unwrap();
        let resp = loader.get(&url).unwrap();
        assert_eq!(resp.bytes, b"custom");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn one_handler_serves_every_scheme_it_names() {
        struct Two(Arc<AtomicUsize>);
        impl SchemeHandler for Two {
            fn schemes(&self) -> &[&str] {
                &["one", "Two"]
            }
            fn get(&self, _url: &Url) -> Result<Response, LoadError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(Response::new(Vec::new(), None))
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let mut b = ResourceLoaderBuilder::new();
        b.register(Two(calls.clone()));
        let loader = b.build();
        loader.get(&Url::parse("one://x").unwrap()).unwrap();
        loader.get(&Url::parse("two://y").unwrap()).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn register_is_case_insensitive_and_last_write_wins() {
        let mut b = ResourceLoaderBuilder::new();
        b.register(CountingHandler("MyScheme", Arc::new(AtomicUsize::new(0))));
        let calls = Arc::new(AtomicUsize::new(0));
        b.register(CountingHandler("myscheme", calls.clone()));
        let loader = b.build();
        assert!(loader.supports("MYSCHEME"));
        loader.get(&Url::parse("myscheme://x").unwrap()).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(all(feature = "scheme-file", any(unix, windows, target_os = "wasi")))]
    #[test]
    fn build_registers_file_by_default() {
        let loader = ResourceLoaderBuilder::new().build();
        assert!(loader.supports("file"));
        assert!(!loader.supports("app"), "app:// has no sensible default");
    }
}
