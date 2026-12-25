//! The Win32 clipboard, `CF_UNICODETEXT`.

use std::ffi::c_void;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use crate::{Clipboard, ClipboardError};

/// Windows text on the clipboard ends lines with `\r\n` (what Notepad and
/// friends expect); rwg's text uses `\n`. Reading converts back.
fn crlf(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('\n') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut prev = '\0';
    for c in text.chars() {
        if c == '\n' && prev != '\r' {
            out.push('\r');
        }
        out.push(c);
        prev = c;
    }
    out.into()
}

/// The Windows clipboard. `owner` (an `HWND` as `isize`) becomes the
/// clipboard owner on a write; a host passes its main window.
#[derive(Clone, Copy, Debug)]
pub struct SystemClipboard {
    owner: Option<isize>,
}

impl SystemClipboard {
    pub fn new(owner: Option<isize>) -> Self {
        SystemClipboard { owner }
    }

    /// Open the clipboard for the length of `f`. Another process may hold it
    /// for a moment: retry briefly before giving up.
    fn with_open<R>(
        &self,
        f: impl FnOnce() -> Result<R, ClipboardError>,
    ) -> Result<R, ClipboardError> {
        let owner = self.owner.map(|h| HWND(h as *mut c_void));
        let mut tries = 0;
        loop {
            // SAFETY: plain Win32 call; `owner` is the host's window or none.
            match unsafe { OpenClipboard(owner) } {
                Ok(()) => break,
                Err(e) if tries >= 10 => return Err(ClipboardError(format!("open: {e}"))),
                Err(_) => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        let out = f();
        // SAFETY: we opened it above, on this thread.
        let _ = unsafe { CloseClipboard() };
        out
    }
}

impl Clipboard for SystemClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        let wide: Vec<u16> = crlf(text)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        self.with_open(|| {
            // SAFETY: the clipboard is open on this thread (`with_open`).
            unsafe { EmptyClipboard() }.map_err(|e| ClipboardError(format!("empty: {e}")))?;
            // SAFETY: a fresh movable block of `bytes` bytes, ours until
            // `SetClipboardData` takes it.
            let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
                .map_err(|e| ClipboardError(format!("alloc: {e}")))?;
            // SAFETY: `mem` is a live block we own; a successful lock gives
            // `bytes` writable bytes, `wide` has exactly that many.
            unsafe {
                let p = GlobalLock(mem) as *mut u16;
                if p.is_null() {
                    let _ = GlobalFree(Some(mem));
                    return Err(ClipboardError("lock failed".into()));
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(mem);
            }
            // SAFETY: the clipboard is open and emptied by us; on success the
            // system owns `mem`, on failure it is still ours to free.
            match unsafe { SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(mem.0))) } {
                Ok(_) => Ok(()),
                Err(e) => {
                    // SAFETY: not taken by the clipboard; ours to free.
                    let _ = unsafe { GlobalFree(Some(mem)) };
                    Err(ClipboardError(format!("set: {e}")))
                }
            }
        })
    }

    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        // SAFETY: plain Win32 query, no clipboard ownership needed.
        if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32) }.is_err() {
            return Ok(None);
        }
        self.with_open(|| {
            // SAFETY: the clipboard is open on this thread (`with_open`); the
            // handle stays the clipboard's, we only read it while locked.
            let h = match unsafe { GetClipboardData(CF_UNICODETEXT.0 as u32) } {
                Ok(h) => HGLOBAL(h.0),
                Err(_) => return Ok(None),
            };
            // SAFETY: `h` is the clipboard's live CF_UNICODETEXT block: a
            // NUL-terminated UTF-16 string while locked.
            unsafe {
                let p = GlobalLock(h) as *const u16;
                if p.is_null() {
                    return Ok(None);
                }
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(h);
                Ok(Some(s.replace("\r\n", "\n")))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn line_ends_become_crlf_once() {
        assert_eq!(super::crlf("a\nb\r\nc\n"), "a\r\nb\r\nc\r\n");
        assert_eq!(super::crlf("plain"), "plain");
    }
}
