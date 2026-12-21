//! Writable Shell objects for drag sources. No system clipboard mutation.
use super::*;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::System::Com::STGMEDIUM_0;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Shell::SHCreateDataObject;
use windows::core::w;

impl DataObject {
    /// An empty, writable Shell data object. Call on an OLE-initialized thread.
    pub fn empty() -> Result<Self, ClipboardError> {
        // SAFETY: no PIDLs or inner object. The Shell returns an owned interface.
        unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }
            .map(Self::new)
            .map_err(err)
    }

    /// Offer an HGLOBAL format by its clipboard format id. For indexed or
    /// streamed content supply a native IDataObject instead.
    pub fn set_bytes(&self, format: u16, bytes: &[u8]) -> Result<(), ClipboardError> {
        if format == 0 || bytes.is_empty() {
            return Err(ClipboardError("missing format or data".into()));
        }
        let request = FORMATETC {
            cfFormat: format,
            ..file_format()
        };
        // SAFETY: movable, zero-filled storage (including any allocator padding).
        let global =
            unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }.map_err(err)?;
        let medium = Medium(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: global },
            ..Default::default()
        });
        // SAFETY: the medium owns the handle until successful SetData.
        unsafe {
            let dst = GlobalLock(global);
            if dst.is_null() {
                return Err(ClipboardError("cannot lock drag data".into()));
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast(), bytes.len());
            let _ = GlobalUnlock(global);
            self.native
                .SetData(&request, &medium.0, true)
                .map_err(err)?;
        }
        std::mem::forget(medium);
        Ok(())
    }

    pub fn set_text(&self, text: &str) -> Result<(), ClipboardError> {
        if text.contains('\0') {
            return Err(ClipboardError("embedded NUL in drag text".into()));
        }
        let bytes: Vec<_> = text
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        self.set_bytes(CF_UNICODETEXT.0, &bytes)
    }

    /// Offer existing paths as Unicode CF_HDROP, without reading the files.
    pub fn set_files(&self, paths: &[impl AsRef<Path>]) -> Result<(), ClipboardError> {
        let mut bytes = vec![0; 20];
        bytes[0] = 20; // DROPFILES.pFiles
        bytes[16] = 1; // fWide
        if paths.is_empty() {
            return Err(ClipboardError("empty file list".into()));
        }
        for path in paths {
            let path = path.as_ref();
            if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == 0) {
                return Err(ClipboardError("expected an absolute file path".into()));
            }
            bytes.extend(
                path.as_os_str()
                    .encode_wide()
                    .chain([0])
                    .flat_map(u16::to_le_bytes),
            );
        }
        bytes.extend([0, 0]);
        self.set_bytes(CF_HDROP.0, &bytes)
    }

    pub fn set_html(&self, fragment: &str) -> Result<(), ClipboardError> {
        // SAFETY: a static NUL-terminated clipboard format name.
        let format = unsafe { RegisterClipboardFormatW(w!("HTML Format")) };
        self.set_bytes(format as u16, html(fragment).as_bytes())
    }
}

fn html(fragment: &str) -> String {
    const BEFORE: &str = "<html><body><!--StartFragment-->";
    const AFTER: &str = "<!--EndFragment--></body></html>";
    let header = |start: usize| {
        let first = start + BEFORE.len();
        let last = first + fragment.len();
        let end = last + AFTER.len();
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{first:010}\r\nEndFragment:{last:010}\r\n"
        )
    };
    format!("{}{BEFORE}{fragment}{AFTER}\0", header(header(0).len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

    #[test]
    fn shell_object_round_trip() {
        // SAFETY: an isolated test thread, balanced after COM references drop.
        unsafe { OleInitialize(None).unwrap() };
        {
            let object = DataObject::empty().unwrap();
            let paths = [std::env::current_exe().unwrap(), std::env::temp_dir()];
            object.set_files(&paths).unwrap();
            object.set_text("copy").unwrap();
            object.set_html("<b>copy</b>").unwrap();
            assert!(object.has_files());
            assert_eq!(
                object
                    .files()
                    .unwrap()
                    .into_iter()
                    .map(|f| f.path)
                    .collect::<Vec<_>>(),
                paths
            );
            assert!(
                object
                    .formats()
                    .unwrap()
                    .iter()
                    .any(|f| f.name().as_deref() == Some("HTML Format"))
            );
            assert!(object.set_files(&["relative"]).is_err());
            assert!(object.set_text("a\0b").is_err());
        }
        // SAFETY: balances the successful call above.
        unsafe { OleUninitialize() };
    }

    #[test]
    fn html_offsets_count_utf8_bytes() {
        let block = html("<p>\u{20ac}</p>");
        let offsets: Vec<usize> = block
            .lines()
            .skip(1)
            .take(4)
            .map(|s| s.split_once(':').unwrap().1.parse().unwrap())
            .collect();
        assert_eq!(&block[offsets[2]..offsets[3]], "<p>\u{20ac}</p>");
        assert!(block[offsets[0]..offsets[1]].ends_with("</html>"));
        assert_eq!(offsets[1], block.len() - 1);
    }
}
