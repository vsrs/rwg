//! Writable offers use a dedicated pasteboard. Only the creator releases
//! its server-side storage. Wrapped application and drop boards are borrowed.
use super::*;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboardTypeHTML, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSData, NSString};
use std::path::Path;

/// One advertised AppKit pasteboard type.
pub struct DataFormat(Retained<NSString>);

impl DataFormat {
    pub fn native(&self) -> &NSString {
        &self.0
    }

    pub fn name(&self) -> Option<String> {
        Some(self.0.to_string())
    }
}

impl Drop for DataObject {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: this is our unique pasteboard. AppKit declares
            // releaseGlobally as oneway void, omitted by the bindings.
            unsafe {
                let _: () = objc2::msg_send![&*self.native, releaseGlobally];
            }
        }
    }
}

impl DataObject {
    /// An independent writable offer. Never touches the general clipboard.
    pub fn empty() -> Result<Self, ClipboardError> {
        let mut object = Self::new(NSPasteboard::pasteboardWithUniqueName());
        object.owned = true;
        Ok(object)
    }

    /// The advertised types, without asking providers for data.
    pub fn formats(&self) -> Result<Vec<DataFormat>, ClipboardError> {
        Ok(self
            .native
            .types()
            .iter()
            .flat_map(|types| types.iter())
            .map(DataFormat)
            .collect())
    }

    /// Add a native representation to the first item, identified by its UTI.
    pub fn set_bytes(&self, format: &str, bytes: &[u8]) -> Result<(), ClipboardError> {
        if format.is_empty() || format.contains('\0') || bytes.is_empty() {
            return Err(ClipboardError("missing format or data".into()));
        }
        self.write(&NSString::from_str(format), bytes)
    }

    fn write(&self, ty: &NSString, bytes: &[u8]) -> Result<(), ClipboardError> {
        // SAFETY: no owner is required when providing data immediately.
        unsafe {
            self.native
                .addTypes_owner(&NSArray::from_slice(&[ty]), None);
        }
        if !self
            .native
            .setData_forType(Some(&NSData::with_bytes(bytes)), ty)
        {
            return Err(ClipboardError(format!("cannot offer {ty}")));
        }
        Ok(())
    }

    pub fn set_text(&self, text: &str) -> Result<(), ClipboardError> {
        if text.contains('\0') {
            return Err(ClipboardError("embedded NUL in drag text".into()));
        }
        // SAFETY: AppKit's exported UTF-8 text type.
        self.write(unsafe { NSPasteboardTypeString }, text.as_bytes())
    }

    pub fn set_html(&self, fragment: &str) -> Result<(), ClipboardError> {
        // SAFETY: AppKit's exported HTML type.
        self.write(unsafe { NSPasteboardTypeHTML }, fragment.as_bytes())
    }

    /// Offer one file URL per item. Other representations stay on item zero.
    pub fn set_files(&self, paths: &[impl AsRef<Path>]) -> Result<(), ClipboardError> {
        let urls = paths
            .iter()
            .map(|path| {
                let path = path.as_ref();
                let text = path
                    .to_str()
                    .filter(|s| path.is_absolute() && !s.contains('\0'))
                    .ok_or_else(|| ClipboardError("expected an absolute file path".into()))?;
                NSURL::fileURLWithPath(&NSString::from_str(text))
                    .absoluteString()
                    .ok_or_else(|| ClipboardError("invalid file URL".into()))
            })
            .collect::<Result<Vec<_>, ClipboardError>>()?;
        let (first, rest) = urls
            .split_first()
            .ok_or_else(|| ClipboardError("empty file list".into()))?;
        // SAFETY: AppKit's exported file URL type.
        let ty = unsafe { NSPasteboardTypeFileURL };
        // Replacing an existing multi-item list must never leave stale paths
        // in the offer. An application-owned board can have unrelated items,
        // so do not clear it implicitly.
        if self
            .native
            .pasteboardItems()
            .is_some_and(|items| items.len() > 1 && self.has_files())
        {
            return Err(ClipboardError("file list already supplied".into()));
        }
        self.write(ty, first.to_string().as_bytes())?;
        let mut items = Vec::with_capacity(rest.len());
        for url in rest {
            let item = objc2_app_kit::NSPasteboardItem::new();
            if !item.setString_forType(url, ty) {
                return Err(ClipboardError("cannot offer file URL".into()));
            }
            items.push(item);
        }
        let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
            .iter()
            .map(|item| ProtocolObject::from_ref(&**item))
            .collect();
        if !writers.is_empty() && !self.native.writeObjects(&NSArray::from_slice(&writers)) {
            return Err(ClipboardError("cannot offer file URLs".into()));
        }
        Ok(())
    }
}
