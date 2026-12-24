use super::*;
mod write;
use std::{marker::PhantomData, os::windows::ffi::OsStringExt, rc::Rc};
use windows::Win32::System::Com::{
    CoTaskMemFree, DATADIR_GET, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::GetClipboardFormatNameW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, OleGetClipboard, ReleaseStgMedium};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// An owned COM reference, confined to the UI apartment. A native session
/// keeps it alive until its completion hook has returned (ADR-0301).
pub struct DataObject {
    native: IDataObject,
    _thread: PhantomData<Rc<()>>,
}

/// An enumerated FORMATETC, including its owned target-device allocation.
/// Its availability remains a hint: GetData can still fail later.
pub struct DataFormat(FORMATETC);
impl DataFormat {
    pub fn native(&self) -> &FORMATETC {
        &self.0
    }
    pub fn name(&self) -> Option<String> {
        let mut name = [0u16; 256];
        // SAFETY: a format id and an output buffer of the declared length.
        let n = unsafe { GetClipboardFormatNameW(self.0.cfFormat as u32, &mut name) };
        (n > 0).then(|| String::from_utf16_lossy(&name[..n as usize]))
    }
}
impl Drop for DataFormat {
    fn drop(&mut self) {
        // SAFETY: EnumFormatEtc transfers this allocation to the caller.
        unsafe {
            CoTaskMemFree(Some(self.0.ptd.cast()));
        }
    }
}

struct Medium(STGMEDIUM);
impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: exactly one release of the medium returned by GetData,
        // respecting its pUnkForRelease and medium ownership.
        unsafe {
            ReleaseStgMedium(&mut self.0);
        }
    }
}

impl DataObject {
    /// Get the system clipboard offer on an OLE-initialized UI thread.
    /// This bypasses any document text clipboard. No format is requested.
    /// Providers may render data on demand or become unavailable later.
    /// Release the offer on this thread before uninitializing OLE.
    pub fn from_clipboard() -> Result<Self, ClipboardError> {
        // SAFETY: OLE supplies an owned apartment-local reference on success.
        unsafe { OleGetClipboard() }.map(Self::new).map_err(err)
    }

    pub fn new(native: IDataObject) -> Self {
        Self {
            native,
            _thread: PhantomData,
        }
    }
    pub fn native(&self) -> &IDataObject {
        &self.native
    }

    pub fn formats(&self) -> Result<Vec<DataFormat>, ClipboardError> {
        // SAFETY: live apartment-local object; enumerator owns its COM ref.
        let iter = unsafe { self.native.EnumFormatEtc(DATADIR_GET.0 as u32) }.map_err(err)?;
        let mut formats = Vec::new();
        loop {
            let mut value = FORMATETC::default();
            let mut count = 0;
            // SAFETY: one initialized output FORMATETC and count. On S_FALSE
            // the enumerator may return zero entries.
            unsafe { iter.Next(std::slice::from_mut(&mut value), Some(&mut count)) }
                .ok()
                .map_err(err)?;
            if count == 0 {
                break;
            }
            formats.push(DataFormat(value));
        }
        Ok(formats)
    }

    pub fn has_files(&self) -> bool {
        // SAFETY: the request has no device allocation and lives through the call.
        unsafe { self.native.QueryGetData(&file_format()).is_ok() }
    }

    /// Reads offered paths and queries each entry's filesystem metadata.
    /// Failed metadata leaves Unknown kind. Remote/provider queries can block;
    /// call from cold native hooks, not per frame or dragover.
    pub fn files(&self) -> Result<Vec<DroppedFile>, ClipboardError> {
        // SAFETY: COM returns an owned medium, guarded before any early return.
        let medium = Medium(unsafe { self.native.GetData(&file_format()) }.map_err(err)?);
        if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
            return Err(ClipboardError("file list is not HGLOBAL".into()));
        }
        // SAFETY: TYMED_HGLOBAL selects this union member.
        let handle = unsafe { medium.0.u.hGlobal };
        // Validate the external block before passing it to Shell's parser.
        // SAFETY: a live owned HGLOBAL; the lock stays until validation ends.
        let size = unsafe { GlobalSize(handle) };
        // SAFETY: the owned medium keeps this HGLOBAL live through the lock.
        let raw = unsafe { GlobalLock(handle) };
        if raw.is_null() {
            return Err(ClipboardError("cannot lock file list".into()));
        }
        // SAFETY: GlobalSize bounds the locked allocation.
        let valid =
            validate_dropfiles(unsafe { std::slice::from_raw_parts(raw.cast::<u8>(), size) });
        // SAFETY: balances the successful lock, including invalid input.
        unsafe {
            let _ = GlobalUnlock(handle);
        }
        valid?;
        let drop = HDROP(handle.0);
        // SAFETY: the validated file-list medium remains alive for all queries.
        let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
        let mut files = Vec::new();
        for i in 0..count {
            // SAFETY: asks the required length for an existing list entry.
            let length = unsafe { DragQueryFileW(drop, i, None) } as usize;
            let mut path = vec![0u16; length + 1];
            // SAFETY: allocated the exact required length plus terminator.
            let copied = unsafe { DragQueryFileW(drop, i, Some(&mut path)) } as usize;
            if copied != length {
                return Err(ClipboardError("file-list entry changed during read".into()));
            }
            let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(&path[..copied]));
            files.push(DroppedFile::from_path(path));
        }
        Ok(files)
    }
}

fn file_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: 1,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}
fn err(e: windows::core::Error) -> ClipboardError {
    ClipboardError(e.to_string())
}

fn validate_dropfiles(bytes: &[u8]) -> Result<(), ClipboardError> {
    let invalid = || ClipboardError("invalid DROPFILES block".into());
    if bytes.len() < 20 {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    let wide = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) != 0;
    if offset < 20 || offset > bytes.len() || (wide && !offset.is_multiple_of(2)) {
        return Err(invalid());
    }
    let data = &bytes[offset..];
    let terminated = if wide {
        let mut zero = false;
        data.as_chunks::<2>().0.iter().any(|b| {
            let next = *b == [0, 0];
            let end = zero && next;
            zero = next;
            end
        })
    } else {
        data.windows(2).any(|p| p == [0, 0])
    };
    if !terminated {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_file_list_requires_a_bounded_double_terminator() {
        for bytes in [vec![], vec![0; 19], vec![0; 20]] {
            assert!(validate_dropfiles(&bytes).is_err());
        }
        let mut bytes = vec![0; 20];
        bytes[..4].copy_from_slice(&20u32.to_le_bytes());
        bytes[16] = 1;
        bytes.extend_from_slice(&[65, 0, 0, 0]);
        assert!(validate_dropfiles(&bytes).is_err());
        bytes.extend_from_slice(&[0, 0]);
        assert!(validate_dropfiles(&bytes).is_ok());
        bytes[0] = 21;
        assert!(validate_dropfiles(&bytes).is_err());
    }
}
