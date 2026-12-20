//! Native offers from a drag source or an explicit system clipboard request.
use crate::ClipboardError;
use std::path::PathBuf;

/// Best-effort filesystem type, not a promise that the path will stay accessible.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DroppedFileKind {
    File,
    Folder,
    /// Missing, inaccessible, symbolic-link, or other non-regular entry.
    #[default]
    Unknown,
}

impl DroppedFileKind {
    /// Stable spelling used by the default JavaScript file-drop projection.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Folder => "folder",
            Self::Unknown => "unknown",
        }
    }
}

/// One filesystem path offered by a drag source; no file contents are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedFile {
    pub name: String,
    pub path: PathBuf,
    /// Best-effort metadata at read time. Unavailable and linked entries are
    /// Unknown; consumers must still validate paths when using them later.
    pub kind: DroppedFileKind,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl DroppedFile {
    /// Native path lists do not reliably supply type attributes. Query metadata
    /// once per read, outside frames; never inspect contents or follow links.
    /// Network/provider paths can make this synchronous metadata query block.
    /// An unavailable type does not invalidate the offered path (ADR-0305).
    fn from_path(path: PathBuf) -> Self {
        let kind = match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => DroppedFileKind::File,
            Ok(meta) if meta.is_dir() => DroppedFileKind::Folder,
            _ => DroppedFileKind::Unknown,
        };
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self { name, path, kind }
    }
}

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{DataFormat, DataObject};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{DataFormat, DataObject};

// Portable engines can name the hook argument without depending on a host.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub struct DataObject {
    _private: (),
}
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
impl DataObject {
    pub fn has_files(&self) -> bool {
        false
    }
    pub fn files(&self) -> Result<Vec<DroppedFile>, ClipboardError> {
        Err(ClipboardError(
            "native data objects need a platform host".into(),
        ))
    }
}

/// Local paths offered by a Linux drag source. Independent of CLIPBOARD.
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct DataObject(std::sync::Arc<[PathBuf]>);
#[cfg(target_os = "linux")]
impl DataObject {
    pub fn from_local_paths(paths: Vec<PathBuf>) -> Result<Self, ClipboardError> {
        if paths
            .iter()
            .any(|p| !p.is_absolute() || p.as_os_str().as_encoded_bytes().contains(&0))
        {
            return Err(ClipboardError("expected absolute local paths".into()));
        }
        Ok(Self(paths.into()))
    }
    pub fn has_files(&self) -> bool {
        !self.0.is_empty()
    }
    pub fn files(&self) -> Result<Vec<DroppedFile>, ClipboardError> {
        Ok(self.0.iter().cloned().map(DroppedFile::from_path).collect())
    }
}
