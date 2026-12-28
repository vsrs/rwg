use super::*;
mod write;
use objc2::rc::Retained;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL};
use objc2_foundation::{NSArray, NSDictionary, NSObject, NSURL};
pub use write::DataFormat;

/// An owned reference to the offered pasteboard, confined to the UI thread.
/// Retaining a drag pasteboard does not keep its promised data available.
/// Read representations needed after the drag during the drop callback.
pub struct DataObject {
    native: Retained<NSPasteboard>,
    owned: bool,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl DataObject {
    /// Get the general pasteboard on the UI thread, bypassing any document
    /// text clipboard. The board remains live and its contents can change.
    /// Dropping this wrapper never releases the general board globally.
    pub fn from_clipboard() -> Result<Self, ClipboardError> {
        Ok(Self::new(NSPasteboard::generalPasteboard()))
    }

    pub fn new(native: Retained<NSPasteboard>) -> Self {
        Self {
            native,
            owned: false,
            _thread: std::marker::PhantomData,
        }
    }
    pub fn native(&self) -> &NSPasteboard {
        &self.native
    }
    pub fn has_files(&self) -> bool {
        // SAFETY: AppKit's exported pasteboard type, on the UI thread.
        let ty = unsafe { NSPasteboardTypeFileURL };
        self.native
            .availableTypeFromArray(&NSArray::from_slice(&[ty]))
            .is_some()
    }
    /// Reads offered paths and queries each entry's filesystem metadata.
    /// Failed metadata leaves Unknown kind. Remote/provider queries can block;
    /// call from cold native hooks, not per frame or dragover.
    pub fn files(&self) -> Result<Vec<DroppedFile>, ClipboardError> {
        self.map_file_paths(DroppedFile::from_path)
    }

    /// Read all file URLs in offer order without querying filesystem metadata.
    /// The pasteboard provider can still block while supplying the URLs.
    pub fn file_paths(&self) -> Result<Vec<std::path::PathBuf>, ClipboardError> {
        self.map_file_paths(std::convert::identity)
    }

    fn map_file_paths<T>(
        &self,
        map: impl Fn(std::path::PathBuf) -> T,
    ) -> Result<Vec<T>, ClipboardError> {
        use objc2::{ClassType, msg_send};
        let classes = NSArray::from_slice(&[NSURL::class()]);
        let options: Retained<NSDictionary<objc2_foundation::NSString, NSObject>> =
            NSDictionary::new();
        // SAFETY: only NSURL instances are requested. The result belongs to
        // the autorelease pool and is retained by the typed message return.
        let urls: Option<Retained<NSArray<NSURL>>> = unsafe {
            msg_send![&*self.native, readObjectsForClasses: &*classes, options: &*options]
        };
        let mut files = Vec::new();
        for url in urls.iter().flat_map(|a| a.iter()) {
            if !url.isFileURL() {
                continue;
            }
            let path = url
                .path()
                .ok_or_else(|| ClipboardError("file URL has no path".into()))?;
            let path = std::path::PathBuf::from(path.to_string());
            files.push(map(path));
        }
        Ok(files)
    }
}
