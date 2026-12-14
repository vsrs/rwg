//! The macOS pasteboard, plain text (`NSPasteboardTypeString`, ADR-0244).

use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;

use crate::{Clipboard, ClipboardError};

/// Text another app put with `\r\n` or `\r` line ends reads with `\n`,
/// rwg's.
fn lf(text: String) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text
    }
}

/// The system's general pasteboard - what Command+C / V use everywhere.
pub struct SystemClipboard {
    board: Retained<NSPasteboard>,
}

impl SystemClipboard {
    /// The general pasteboard.
    pub fn new() -> Self {
        SystemClipboard {
            board: NSPasteboard::generalPasteboard(),
        }
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for SystemClipboard {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.board.clearContents();
        // SAFETY: a constant AppKit exports
        let ty = unsafe { NSPasteboardTypeString };
        if self.board.setString_forType(&NSString::from_str(text), ty) {
            Ok(())
        } else {
            Err(ClipboardError("the pasteboard refused the text".into()))
        }
    }

    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        // SAFETY: a constant AppKit exports
        let ty = unsafe { NSPasteboardTypeString };
        Ok(self.board.stringForType(ty).map(|s| lf(s.to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasteboard_round_trips_text_and_reads_lf() {
        // a pasteboard of its own: the user's clipboard is left alone
        let mut c = SystemClipboard {
            board: NSPasteboard::pasteboardWithUniqueName(),
        };
        assert_eq!(c.text(), Ok(None));
        c.set_text("h\u{e9}llo\nw\u{f6}rld \u{1F600}").unwrap();
        assert_eq!(
            c.text(),
            Ok(Some("h\u{e9}llo\nw\u{f6}rld \u{1F600}".into()))
        );
        c.set_text("a\r\nb\rc").unwrap();
        assert_eq!(c.text(), Ok(Some("a\nb\nc".into())));
    }
}
