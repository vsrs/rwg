//! Shared diagnostics for rwg subsystems.
//!
//! [`Diagnostics`] is a cheap, cloneable handle. Replacing its sink affects all
//! existing holders, including script `console.*` bindings created earlier.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

use std::fmt;
use std::sync::{Arc, RwLock};

/// Severity of a diagnostic message.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum DiagnosticLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl fmt::Display for DiagnosticLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        })
    }
}

/// Optional source position attached by a parser or resource loader.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceLocation {
    pub source: Arc<str>,
    pub line: u32,
    pub column: u32,
}

/// A message emitted by an rwg subsystem.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Diagnostic {
    pub level: DiagnosticLevel,
    /// Stable subsystem identifier, for example `script.console` or
    /// `css.parser`.
    pub target: &'static str,
    pub message: String,
    pub location: Option<SourceLocation>,
}

impl Diagnostic {
    pub fn new(level: DiagnosticLevel, target: &'static str, message: impl Into<String>) -> Self {
        Self {
            level,
            target,
            message: message.into(),
            location: None,
        }
    }

    pub fn at(mut self, source: impl Into<Arc<str>>, line: u32, column: u32) -> Self {
        self.location = Some(SourceLocation {
            source: source.into(),
            line,
            column,
        });
        self
    }
}

/// Receives diagnostics. Implement this in an application to forward rwg
/// messages into its logging system.
pub trait DiagnosticSink: Send + Sync + 'static {
    fn emit(&self, diagnostic: &Diagnostic);
}

/// A shared sink is a sink: keep a clone to read what it recorded.
impl<T: DiagnosticSink + ?Sized> DiagnosticSink for Arc<T> {
    fn emit(&self, diagnostic: &Diagnostic) {
        (**self).emit(diagnostic)
    }
}

struct StderrSink;

impl DiagnosticSink for StderrSink {
    fn emit(&self, diagnostic: &Diagnostic) {
        if let Some(location) = &diagnostic.location {
            eprintln!(
                "[rwg/{}/{}/{}:{}:{}] {}",
                diagnostic.target,
                diagnostic.level,
                location.source,
                location.line,
                location.column,
                diagnostic.message
            );
        } else {
            eprintln!(
                "[rwg/{}/{}] {}",
                diagnostic.target, diagnostic.level, diagnostic.message
            );
        }
    }
}

/// A shared routing handle for diagnostics.
///
/// The default sink writes to stderr. Replacing the sink affects every clone of
/// this handle, including already-created script runtimes.
#[derive(Clone)]
pub struct Diagnostics {
    sink: Arc<RwLock<Arc<dyn DiagnosticSink>>>,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self::new(StderrSink)
    }
}

impl Diagnostics {
    pub fn new(sink: impl DiagnosticSink) -> Self {
        Self {
            sink: Arc::new(RwLock::new(Arc::new(sink))),
        }
    }

    pub fn set_sink(&self, sink: impl DiagnosticSink) {
        *self
            .sink
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Arc::new(sink);
    }

    pub fn emit(&self, diagnostic: Diagnostic) {
        let sink = self
            .sink
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        sink.emit(&diagnostic);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<Diagnostic>>);

    impl DiagnosticSink for RecordingSink {
        fn emit(&self, diagnostic: &Diagnostic) {
            self.0.lock().unwrap().push(diagnostic.clone());
        }
    }

    #[test]
    fn replacing_sink_updates_existing_handles() {
        let diagnostics = Diagnostics::default();
        let clone = diagnostics.clone();
        let sink = Arc::new(RecordingSink::default());
        diagnostics.set_sink(sink.clone());
        clone.emit(Diagnostic::new(DiagnosticLevel::Info, "test", "hello"));
        assert_eq!(sink.0.lock().unwrap()[0].message, "hello");
    }

    #[test]
    fn level_display_covers_every_variant() {
        // the RecordingSink test above only ever emits at `Info`; walk every
        // variant explicitly so the `Display` match arms are all exercised.
        assert_eq!(DiagnosticLevel::Trace.to_string(), "trace");
        assert_eq!(DiagnosticLevel::Debug.to_string(), "debug");
        assert_eq!(DiagnosticLevel::Info.to_string(), "info");
        assert_eq!(DiagnosticLevel::Warn.to_string(), "warn");
        assert_eq!(DiagnosticLevel::Error.to_string(), "error");
    }

    #[test]
    fn at_attaches_a_source_location() {
        let d = Diagnostic::new(DiagnosticLevel::Warn, "css.parser", "bad selector").at(
            "style.css",
            3,
            7,
        );
        let loc = d.location.expect("location should be set by `at`");
        assert_eq!(&*loc.source, "style.css");
        assert_eq!(loc.line, 3);
        assert_eq!(loc.column, 7);
    }

    #[test]
    fn default_stderr_sink_does_not_panic_with_or_without_a_location() {
        // Default's StderrSink is otherwise never exercised by any test
        // (RecordingSink always replaces it first) -- both of its emit()
        // branches (with and without a location) should at least run
        // cleanly through the real default routing path.
        let diagnostics = Diagnostics::default();
        diagnostics.emit(Diagnostic::new(
            DiagnosticLevel::Error,
            "test",
            "no location",
        ));
        diagnostics.emit(
            Diagnostic::new(DiagnosticLevel::Error, "test", "with location").at("style.css", 1, 1),
        );
    }
}
