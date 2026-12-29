//! `rwg-clipboard` - the clipboard, behind a trait (ADR-0081,
//! `docs/adrs/ADR-0081.md`).
//!
//! The engine talks to a [`Clipboard`]: a `Document` starts with a
//! [`MemoryClipboard`] of its own (tests and headless hosts never touch the
//! system clipboard), and a platform host installs the real one -
//! `SystemClipboard` on Windows and macOS, via [`system`].
//!
//! The `Clipboard` trait covers text editing. With the `data-object` feature
//! on Windows, macOS, X11 and Wayland, `DataObject::from_clipboard()` gives
//! applications the system offer with its native formats. Drop handlers receive their own
//! independent `DataObject` from the drag source (ADR-0301).

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "data-object")]
mod data_object;
#[cfg(all(
    any(windows, target_os = "macos", target_os = "linux"),
    feature = "data-object"
))]
pub use data_object::DataFormat;
#[cfg(feature = "data-object")]
pub use data_object::{DataObject, DroppedFile, DroppedFileKind};
#[cfg(all(target_os = "linux", feature = "data-object"))]
pub use data_object::{SelectionData, install_selection};

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::SystemClipboard;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::SystemClipboard;

/// An opaque version of the system clipboard. Compare versions for equality
/// around a deferred read. A version does not keep the offered data alive.
#[cfg(any(windows, target_os = "macos"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipboardVersion(u64);

#[cfg(any(windows, target_os = "macos"))]
impl ClipboardVersion {
    /// Read the platform change counter without requesting clipboard contents.
    /// Windows can defer the increment until a delayed format is rendered.
    pub fn current() -> Self {
        #[cfg(windows)]
        {
            // SAFETY: the window station counter takes no pointers or handles.
            Self(
                unsafe { ::windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
                    .into(),
            )
        }
        #[cfg(target_os = "macos")]
        {
            Self(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u64)
        }
    }
}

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

/// Linux selection generation on the current UI thread. Wayland reports
/// offers to the focused client. X11 also tracks the owner window.
/// Enable clipboard-watch to detect repeated copies from the same owner
/// on displays with XFixes.
#[cfg(target_os = "linux")]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct ClipboardVersion(u64, std::os::raw::c_ulong);

#[cfg(target_os = "linux")]
thread_local! {
    static OWNER: std::cell::RefCell<Option<Box<dyn Fn() -> std::os::raw::c_ulong>>> = const { std::cell::RefCell::new(None) };
    static VERSION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
#[cfg(target_os = "linux")]
impl ClipboardVersion {
    pub fn current() -> Self {
        Self(
            VERSION.get(),
            OWNER.with_borrow(|query| query.as_ref().map_or(0, |f| f())),
        )
    }
    #[doc(hidden)]
    pub fn install_owner(query: impl Fn() -> std::os::raw::c_ulong + 'static) {
        OWNER.replace(Some(Box::new(query)));
        Self::changed();
    }
    #[doc(hidden)]
    pub fn changed() {
        VERSION.set(VERSION.get().wrapping_add(1));
    }
}
