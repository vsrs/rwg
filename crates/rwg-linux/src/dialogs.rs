use rwg_engine::{Window, system_dialogs::*};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{CStr, CString, OsString, c_char, c_void},
    os::fd::AsRawFd,
    os::unix::{ffi::OsStringExt, net::UnixStream},
    path::PathBuf,
    sync::mpsc,
};
use x11_dl::xlib::Window as Xid;

#[repr(C)]
struct Filter {
    name: *const c_char,
    patterns: *const *const c_char,
}
unsafe extern "C" {
    fn rwg_choose(
        parent: *const c_char,
        caption: *const c_char,
        save: i32,
        folder: i32,
        multiple: i32,
        path: *const c_char,
        name: *const c_char,
        filters: *const Filter,
        count: usize,
        cancel: i32,
        receive: extern "C" fn(*mut c_void, *const c_char),
        out: *mut c_void,
    ) -> i32;
}
extern "C" fn receive(out: *mut c_void, path: *const c_char) {
    // SAFETY: rwg_choose calls synchronously, with a live C string and our output vector.
    unsafe {
        (*out.cast::<Vec<PathBuf>>())
            .push(OsString::from_vec(CStr::from_ptr(path).to_bytes().to_vec()).into());
    }
}
fn native(message: String) -> SystemDialogError {
    SystemDialogError::Native { code: -1, message }
}
pub fn choose(
    id: Xid,
    kind: FileDialogKind,
    o: &FileDialogOptions,
    cancel: i32,
) -> FileDialogResult {
    use FileDialogKind::*;
    let parent = CString::new(format!("x11:{id:x}")).unwrap();
    let string = |s: &str| {
        CString::new(s).map_err(|_| SystemDialogError::InvalidOptions("Embedded NUL".into()))
    };
    let caption = string(o.caption.as_deref().unwrap_or(match kind {
        Open => "Open File",
        Save => "Save As",
        Folder => "Select Folder",
    }))?;
    let path = o
        .path
        .as_ref()
        .map(|p| CString::new(p.as_os_str().as_encoded_bytes()))
        .transpose()
        .map_err(|_| native("Invalid path".into()))?;
    let name = o.name.as_deref().map(string).transpose()?;
    let mut storage = Vec::new();
    for f in &o.filters {
        let patterns = f
            .patterns
            .iter()
            .map(|p| string(p))
            .collect::<Result<Vec<_>, _>>()?;
        let mut pointers = patterns.iter().map(|p| p.as_ptr()).collect::<Vec<_>>();
        pointers.push(std::ptr::null());
        storage.push((string(&f.name)?, patterns, pointers));
    }
    let filters = storage
        .iter()
        .map(|(name, _, ptrs)| Filter {
            name: name.as_ptr(),
            patterns: ptrs.as_ptr(),
        })
        .collect::<Vec<_>>();
    let mut paths = Vec::<PathBuf>::new();
    let ptr = |s: &Option<CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
    // SAFETY: storage owns all nested strings until the native dialog returns.
    let status = unsafe {
        rwg_choose(
            parent.as_ptr(),
            caption.as_ptr(),
            (kind == Save).into(),
            (kind == Folder).into(),
            o.multiple.into(),
            ptr(&path),
            ptr(&name),
            filters.as_ptr(),
            filters.len(),
            cancel,
            receive,
            (&mut paths as *mut Vec<PathBuf>).cast(),
        )
    };
    match status {
        0 => Ok(Some(paths)),
        1 => Ok(None),
        _ => Err(native(
            paths
                .pop()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        )),
    }
}

struct Pending {
    _cancel: UnixStream,
    result: mpsc::Receiver<FileDialogResult>,
    finish: FileDialogCompletion,
}
#[derive(Default)]
pub struct Dialogs(RefCell<HashMap<Window, Pending>>);
impl Dialogs {
    pub fn start(
        &self,
        w: Window,
        id: Xid,
        kind: FileDialogKind,
        options: FileDialogOptions,
        finish: FileDialogCompletion,
    ) {
        let Ok((cancel, monitor)) = UnixStream::pair() else {
            return finish(Err(SystemDialogError::NotReady));
        };
        let (tx, result) = mpsc::channel();
        let wake = w.remote();
        if let Err(e) = std::thread::Builder::new()
            .name("rwg-file-chooser".into())
            .spawn(move || {
                let r = choose(id, kind, &options, monitor.as_raw_fd());
                let _ = tx.send(r);
                if let Some(remote) = wake {
                    remote.post(|_| {});
                }
            })
        {
            return finish(Err(native(e.to_string())));
        }
        self.0.borrow_mut().insert(
            w,
            Pending {
                _cancel: cancel,
                result,
                finish,
            },
        );
    }
    pub fn cancel(&self, w: Window) {
        self.0.borrow_mut().remove(&w);
    }
    pub fn drain(&self) {
        loop {
            let next = self
                .0
                .borrow()
                .iter()
                .find_map(|(&w, p)| match p.result.try_recv() {
                    Ok(r) => Some((w, r)),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some((w, Err(SystemDialogError::Aborted)))
                    }
                    _ => None,
                });
            let Some((w, result)) = next else { break };
            let p = self.0.borrow_mut().remove(&w).unwrap();
            (p.finish)(result);
        }
    }
}
