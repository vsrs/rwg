//! Owned native file pickers and a synchronous re-entry barrier (ADR-0285).
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use rwg_engine::Window;
use rwg_engine::system_dialogs::{
    FileDialogCompletion, FileDialogKind, FileDialogOptions, FileDialogResult, SystemDialogError,
};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmDefWindowProc;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Ole::IOleWindow;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog,
    IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HRESULT, Interface, PCWSTR};

pub(crate) const RUN: u32 = WM_APP + 20;
pub(crate) const CANCEL: u32 = WM_APP + 21;
const RESUME: u32 = WM_APP + 22;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct Pending {
    owner: Window,
    kind: FileDialogKind,
    options: FileDialogOptions,
    done: FileDialogCompletion,
}
struct Active {
    owner: Window,
    dialog: Option<IFileDialog>,
    aborted: bool,
}
#[derive(Default)]
struct Deferred {
    dpi: Option<(WPARAM, RECT)>,
    close: bool,
    messages: Vec<(u32, WPARAM, LPARAM)>,
}
#[derive(Default)]
struct State {
    pending: VecDeque<Pending>,
    abandoned: Vec<Pending>,
    active: Option<Active>,
    synchronous: bool,
    deferred: HashMap<isize, Deferred>,
}
thread_local! { static STATE: RefCell<State> = RefCell::default(); }

fn native(error: windows::core::Error) -> SystemDialogError {
    SystemDialogError::Native {
        code: error.code().0,
        message: error.message(),
    }
}
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}
pub(crate) fn paused() -> bool {
    STATE.with(|s| s.borrow().synchronous)
}

pub(crate) fn forget(hwnd: HWND) {
    STATE.with(|s| {
        s.borrow_mut().deferred.remove(&(hwnd.0 as isize));
    });
}

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self, SystemDialogError> {
        // SAFETY: initialized and balanced on this UI thread, including S_FALSE.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                .ok()
                .map_err(native)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard owns one successful initialization on this thread.
        unsafe {
            CoUninitialize();
        }
    }
}

/// Freeze document callbacks before disabling any rwg window: EnableWindow
/// itself sends messages. No AppState reference is obtained by the barrier.
struct Pause(Vec<HWND>);
impl Pause {
    fn enter(owner: HWND) -> Result<Self, SystemDialogError> {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.active.is_some() || s.synchronous {
                return Err(SystemDialogError::Busy);
            }
            s.synchronous = true;
            Ok(())
        })?;
        let mut windows = Vec::new();
        // SAFETY: enumerates this thread only, copying HWND values into our Vec.
        unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
            let mut name = [0u16; 80];
            // SAFETY: live enumeration HWND, fixed output buffer, caller's Vec.
            unsafe {
                let n = GetClassNameW(hwnd, &mut name) as usize;
                let name = String::from_utf16_lossy(&name[..n]);
                if matches!(
                    name.as_str(),
                    "rwg_window_class"
                        | "rwg_view_class"
                        | "rwg_select_popup_class"
                        | "rwg_tooltip_class"
                ) && IsWindowEnabled(hwnd).as_bool()
                {
                    (*(data.0 as *mut Vec<HWND>)).push(hwnd);
                }
            }
            true.into()
        }
        // SAFETY: collection callback/data live until enumeration returns.
        unsafe {
            let _ = EnumThreadWindows(
                GetCurrentThreadId(),
                Some(collect),
                LPARAM(&mut windows as *mut _ as isize),
            );
        }
        // Show owns disabling/restoring its explicit owner. Only suspend the
        // other rwg windows here, preserving the native modal owner's state.
        windows.retain(|&hwnd| hwnd != owner);
        let guard = Self(windows);
        for &hwnd in &guard.0 {
            // SAFETY: our thread's copied window handles; re-entry is now gated.
            unsafe {
                let _ = EnableWindow(hwnd, false);
            }
        }
        Ok(guard)
    }
}
impl Drop for Pause {
    fn drop(&mut self) {
        for &hwnd in &self.0 {
            // SAFETY: restoring only windows this guard disabled. Keep the
            // barrier active until these synchronous notifications return.
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = EnableWindow(hwnd, true);
                }
            }
        }
        let windows = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.synchronous = false;
            s.deferred.keys().copied().collect::<Vec<_>>()
        });
        for raw in windows {
            // SAFETY: replay is posted, never called while the caller's Rust/JS
            // stack is live. A stale handle simply rejects the post.
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), RESUME, WPARAM(0), LPARAM(0));
            }
        }
        let _ = crate::platform::post_dialog_message(RUN);
    }
}

/// Called before either main/view procedure obtains any AppState reference.
/// Pointer-bearing DPI data is copied; input is not replayed into the page.
pub(crate) fn intercept(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if !paused() {
        if msg != RESUME {
            return None;
        }
        let deferred = STATE.with(|s| s.borrow_mut().deferred.remove(&(hwnd.0 as isize)));
        if let Some(deferred) = deferred {
            // SAFETY: no AppState borrow exists here. A copied DPI RECT stays
            // alive for the synchronous message; all posted parameters are values.
            unsafe {
                if let Some((dpi, rect)) = deferred.dpi {
                    SendMessageW(
                        hwnd,
                        WM_DPICHANGED,
                        Some(dpi),
                        Some(LPARAM(&rect as *const _ as isize)),
                    );
                }
                for (m, w, l) in deferred.messages {
                    let _ = PostMessageW(Some(hwnd), m, w, l);
                }
                let _ = PostMessageW(Some(hwnd), WM_SIZE, WPARAM(0), LPARAM(0));
                let _ = PostMessageW(
                    Some(hwnd),
                    crate::window::WM_APP_SETTINGS,
                    WPARAM(0),
                    LPARAM(0),
                );
                let _ = PostMessageW(
                    Some(hwnd),
                    crate::window::WM_APP_RESOURCE_READY,
                    WPARAM(0),
                    LPARAM(0),
                );
                if deferred.close {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
        return Some(LRESULT(0));
    }
    if msg == WM_NCCREATE {
        return None;
    }
    let close = msg == WM_CLOSE || msg == WM_SYSCOMMAND && wp.0 & 0xfff0 == SC_CLOSE as usize;
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let d = s.deferred.entry(hwnd.0 as isize).or_default();
        d.close |= close;
        if msg == WM_DPICHANGED && lp.0 != 0 {
            // SAFETY: WM_DPICHANGED provides a valid RECT for this call only.
            d.dpi = Some((wp, unsafe { *(lp.0 as *const RECT) }));
        }
        if matches!(
            msg,
            WM_ACTIVATE
                | WM_SETFOCUS
                | WM_KILLFOCUS
                | WM_MOUSELEAVE
                | WM_CANCELMODE
                | WM_CAPTURECHANGED
        ) {
            d.messages.retain(|(m, _, _)| *m != msg);
            d.messages.push((msg, wp, lp));
        }
        if close && let Some(active) = &mut s.active {
            active.aborted = true;
        }
    });
    if close {
        let _ = crate::platform::post_dialog_message(CANCEL);
        return Some(LRESULT(0));
    }
    // SAFETY: validate paint without touching document/renderer state. Other
    // native defaults cannot be allowed to destroy or dispatch engine input.
    let answer = unsafe {
        let mut result = LRESULT(0);
        if DwmDefWindowProc(hwnd, msg, wp, lp, &mut result).as_bool() {
            return Some(result);
        }
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 && crate::platform::is_frameless(hwnd) => {
                let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
                let dpi = GetDpiForWindow(hwnd).max(96);
                let padding = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                p.rgrc[0] = crate::chrome::trim_for_custom_chrome(
                    p.rgrc[0],
                    GetSystemMetricsForDpi(SM_CXFRAME, dpi) + padding,
                    GetSystemMetricsForDpi(SM_CYFRAME, dpi) + padding,
                );
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_NCCALCSIZE | WM_NCHITTEST | WM_NCPAINT | WM_NCACTIVATE | WM_SETCURSOR
            | WM_ENABLE | WM_GETMINMAXINFO => DefWindowProcW(hwnd, msg, wp, lp),
            _ => LRESULT(0),
        }
    };
    Some(answer)
}

fn item_path(item: &IShellItem) -> Result<PathBuf, SystemDialogError> {
    // SAFETY: COM returns a task-allocated, nul-terminated UTF-16 path. Copy
    // it losslessly before releasing the allocation; no Rust str conversion.
    unsafe {
        let path = item.GetDisplayName(SIGDN_FILESYSPATH).map_err(native)?;
        let copied = OsString::from_wide(path.as_wide());
        CoTaskMemFree(Some(path.0.cast()));
        Ok(PathBuf::from(copied))
    }
}

fn show(
    owner: Window,
    hwnd: HWND,
    kind: FileDialogKind,
    options: &FileDialogOptions,
) -> FileDialogResult {
    // COM initialization and setters may pump messages too. Reserve before
    // them, not only once Show's interface is available for cancellation.
    struct Showing {
        // Released after Drop clears native COM interface references.
        _apartment: Option<Apartment>,
    }
    impl Drop for Showing {
        fn drop(&mut self) {
            let active = STATE.with(|s| s.borrow_mut().active.take());
            drop(active);
        }
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.active.is_some() {
            return Err(SystemDialogError::Busy);
        }
        s.active = Some(Active {
            owner,
            dialog: None,
            aborted: false,
        });
        Ok(())
    })?;
    let mut showing = Showing { _apartment: None };
    showing._apartment = Some(Apartment::enter()?);
    // SAFETY: all COM objects belong to this initialized UI thread. Local
    // UTF-16 storage outlives each setter, and hwnd is an explicit rwg owner.
    unsafe {
        let open: Option<IFileOpenDialog> = if kind != FileDialogKind::Save {
            Some(CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(native)?)
        } else {
            None
        };
        let dialog: IFileDialog = if let Some(open) = &open {
            open.cast().map_err(native)?
        } else {
            let save: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).map_err(native)?;
            save.cast().map_err(native)?
        };
        let mut flags = dialog.GetOptions().map_err(native)? | FOS_FORCEFILESYSTEM;
        if kind == FileDialogKind::Folder {
            flags |= FOS_PICKFOLDERS;
        }
        if options.multiple {
            flags |= FOS_ALLOWMULTISELECT;
        }
        dialog.SetOptions(flags).map_err(native)?;
        if let Some(caption) = &options.caption {
            dialog
                .SetTitle(PCWSTR(wide(caption).as_ptr()))
                .map_err(native)?;
        }
        if let Some(extension) = &options.extension {
            dialog
                .SetDefaultExtension(PCWSTR(wide(extension).as_ptr()))
                .map_err(native)?;
        }
        let storage: Vec<_> = options
            .filters
            .iter()
            .map(|f| (wide(&f.name), wide(f.patterns.join(";"))))
            .collect();
        let filters: Vec<_> = storage
            .iter()
            .map(|(name, pattern)| COMDLG_FILTERSPEC {
                pszName: PCWSTR(name.as_ptr()),
                pszSpec: PCWSTR(pattern.as_ptr()),
            })
            .collect();
        if !filters.is_empty() {
            dialog.SetFileTypes(&filters).map_err(native)?;
        }
        let mut filename = options.name.as_ref().map(OsString::from);
        if let Some(path) = &options.path {
            if kind == FileDialogKind::Folder && !path.is_dir() {
                return Err(SystemDialogError::InvalidOptions(
                    "folder path must be an existing directory".into(),
                ));
            }
            let folder = if path.is_dir() {
                path.as_path()
            } else {
                if filename.is_none() {
                    filename = path.file_name().map(OsString::from);
                }
                path.parent().unwrap_or(Path::new(""))
            };
            let folder: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(wide(folder).as_ptr()), None).map_err(native)?;
            dialog.SetFolder(&folder).map_err(native)?;
        }
        if let Some(filename) = &filename {
            dialog
                .SetFileName(PCWSTR(wide(filename).as_ptr()))
                .map_err(native)?;
        }
        let aborted = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let active = s.active.as_mut().unwrap();
            active.dialog = Some(dialog.clone());
            active.aborted
        });
        if aborted {
            return Err(SystemDialogError::Aborted);
        }
        let result = dialog.Show(Some(hwnd));
        let aborted = STATE.with(|s| s.borrow().active.as_ref().unwrap().aborted);
        if aborted {
            return Err(SystemDialogError::Aborted);
        }
        match result {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => {
                return Ok(None);
            }
            Err(error) => return Err(native(error)),
            Ok(()) => {}
        }
        if let Some(open) = open {
            let items = open.GetResults().map_err(native)?;
            let count = items.GetCount().map_err(native)?;
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                paths.push(item_path(&items.GetItemAt(i).map_err(native)?)?);
            }
            Ok(Some(paths))
        } else {
            Ok(Some(vec![item_path(&dialog.GetResult().map_err(native)?)?]))
        }
    }
}

pub(crate) fn synchronous(
    owner: Window,
    kind: FileDialogKind,
    options: &FileDialogOptions,
) -> FileDialogResult {
    let hwnd = crate::platform::hwnd_of(owner).ok_or(SystemDialogError::NotReady)?;
    let _pause = Pause::enter(hwnd)?;
    show(owner, hwnd, kind, options)
}

pub(crate) fn asynchronous(
    owner: Window,
    kind: FileDialogKind,
    options: FileDialogOptions,
    done: FileDialogCompletion,
) {
    STATE.with(|s| {
        s.borrow_mut().pending.push_back(Pending {
            owner,
            kind,
            options,
            done,
        })
    });
    if let Err(error) = crate::platform::post_dialog_message(RUN) {
        let pending = STATE.with(|s| s.borrow_mut().pending.pop_back()).unwrap();
        (pending.done)(Err(native(error)));
    }
}

pub(crate) fn cancel(owner: Window) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut keep = VecDeque::new();
        while let Some(request) = s.pending.pop_front() {
            if request.owner == owner {
                s.abandoned.push(request);
            } else {
                keep.push_back(request);
            }
        }
        s.pending = keep;
        if let Some(active) = &mut s.active
            && active.owner == owner
        {
            active.aborted = true;
        }
    });
    let _ = crate::platform::post_dialog_message(CANCEL);
}

/// Release queued backend closures even if WM_QUIT overtook their wake-up.
/// No modal Show remains on the stack once the outer loop has returned.
pub(crate) fn shutdown() {
    let requests = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let mut requests = std::mem::take(&mut s.abandoned);
        requests.extend(s.pending.drain(..));
        requests
    });
    for request in requests {
        (request.done)(Err(SystemDialogError::Aborted));
    }
}

pub(crate) fn dispatch(message: u32) -> bool {
    if message == CANCEL {
        let (dialog, abandoned) = STATE.with(|s| {
            let mut s = s.borrow_mut();
            (
                s.active
                    .as_ref()
                    .filter(|a| a.aborted)
                    .and_then(|a| a.dialog.clone()),
                std::mem::take(&mut s.abandoned),
            )
        });
        if let Some(dialog) = dialog {
            // SAFETY: same-thread COM call, no engine/native RefCell borrow held.
            unsafe {
                let _ = dialog.Close(HRESULT::from_win32(ERROR_CANCELLED.0));
                // While the synchronous re-entry barrier is active, Close
                // can report success without finishing Show on this host.
                // Post native Cancel on its own modal turn too (ADR-0285).
                // Query the live dialog itself, never a foreground HWND.
                if paused()
                    && let Ok(window) = dialog.cast::<IOleWindow>()
                    && let Ok(hwnd) = window.GetWindow()
                {
                    let _ = PostMessageW(
                        Some(hwnd),
                        WM_COMMAND,
                        WPARAM(IDCANCEL.0 as usize),
                        LPARAM(0),
                    );
                }
            }
        }
        for request in abandoned {
            (request.done)(Err(SystemDialogError::Aborted));
        }
        return true;
    }
    if message != RUN {
        return false;
    }
    let request = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.synchronous || s.active.is_some() {
            None
        } else {
            s.pending.pop_front()
        }
    });
    if let Some(request) = request {
        let result = match crate::platform::hwnd_of(request.owner) {
            Some(hwnd) => show(request.owner, hwnd, request.kind, &request.options),
            None => Err(SystemDialogError::Closed),
        };
        (request.done)(result);
        let _ = crate::platform::post_dialog_message(RUN);
    }
    true
}
