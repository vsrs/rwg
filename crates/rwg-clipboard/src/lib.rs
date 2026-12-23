//! `rwg-clipboard` - the clipboard, behind a trait (ADR-0081,
//! `docs/adrs/ADR-0081.md`).
//!
//! The engine talks to a [`Clipboard`]: a `Document` starts with a
//! [`MemoryClipboard`] of its own (tests and headless hosts never touch the
//! system clipboard), and a platform host installs the real one -
//! `SystemClipboard` on Windows and macOS, via [`system`].
//!
//! The general clipboard is text-only: what `<input>` copy / cut / paste
//! and document selection copying need. `DataObject` (`data-object` feature) wraps a
//! native drag offer with file-list helpers and native format access
//! (ADR-0301); it never substitutes the general clipboard for that offer.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "data-object")]
mod data_object;
#[cfg(all(any(windows, target_os = "macos"), feature = "data-object"))]
pub use data_object::DataFormat;
#[cfg(feature = "data-object")]
pub use data_object::{DataObject, DroppedFile, DroppedFileKind};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::SystemClipboard;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::SystemClipboard;

/// Why a clipboard call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardError(pub String);

impl std::fmt::Display for ClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "clipboard: {}", self.0)
    }
}

impl std::error::Error for ClipboardError {}

/// Somewhere text can be put and taken from.
pub trait Clipboard {
    /// Replace the clipboard's contents with `text`.
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError>;

    /// The clipboard's text, or `None` when it holds none (empty, or only
    /// other formats).
    fn text(&mut self) -> Result<Option<String>, ClipboardError>;
}

/// A boxed clipboard is a clipboard.
impl<T: Clipboard + ?Sized> Clipboard for Box<T> {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        (**self).set_text(text)
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        (**self).text()
    }
}

/// A clipboard that lives in the process - what a `Document` starts with.
#[derive(Clone, Debug, Default)]
pub struct MemoryClipboard {
    text: Option<String>,
}

impl Clipboard for MemoryClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.text = Some(text.to_string());
        Ok(())
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        Ok(self.text.clone())
    }
}

/// The platform's clipboard: `SystemClipboard` on Windows (owned by
/// `owner`, a window handle as `isize`, if given) and on macOS (the general
/// pasteboard; no owner), a [`MemoryClipboard`] elsewhere.
pub fn system(owner: Option<isize>) -> impl Clipboard + 'static {
    #[cfg(windows)]
    {
        SystemClipboard::new(owner)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = owner;
        SystemClipboard::new()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = owner;
        MemoryClipboard::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_clipboard_round_trips() {
        let mut c = MemoryClipboard::default();
        assert_eq!(c.text(), Ok(None));
        c.set_text("héllo\nwörld").unwrap();
        assert_eq!(c.text(), Ok(Some("héllo\nwörld".into())));
        c.set_text("").unwrap();
        assert_eq!(c.text(), Ok(Some(String::new())));
    }
}
