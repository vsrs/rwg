//! Run DoDragDrop from the host message window. The source HWND must be
//! available for synchronous IDropTarget callbacks throughout its modal loop.
use super::*;
use rwg_engine::drag_drop::{
    DragResult, DropError,
    source::{DragImage, LocalOffer, Request},
};
use windows::Win32::Foundation::{
    COLORREF, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK, SIZE,
};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Ole::{DoDragDrop, IDropSource, IDropSource_Impl};
use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDragSourceHelper, SHDRAGIMAGE};
use windows::Win32::UI::WindowsAndMessaging::{SM_CXDRAG, SM_CYDRAG, WM_APP};
use windows::core::{BOOL, HRESULT, IUnknown, Interface};

pub(crate) const RUN: u32 = WM_APP + 23;
struct Pending {
    hwnd: HWND,
    window: Window,
    request: Request,
}
thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    static RUNNING: Cell<bool> = const { Cell::new(false) };
    static LOCAL: RefCell<Option<(IUnknown, LocalOffer)>> = const { RefCell::new(None) };
}

pub(crate) fn owner(hwnd: HWND) -> Option<Window> {
    if RUNNING.get() || PENDING.with_borrow(Option::is_some) {
        return None;
    }
    TARGETS.with_borrow(|t| t.get(&(hwnd.0 as isize)).map(|s| s.window))
}

pub(crate) fn threshold(hwnd: HWND) -> Point {
    // SAFETY: metric queries for the window currently handling input.
    unsafe {
        let dpi = GetDpiForWindow(hwnd).max(96);
        let metric = |i| GetSystemMetricsForDpi(i, dpi).max(1) as f32 * 96.0 / dpi as f32;
        Point::new(metric(SM_CXDRAG), metric(SM_CYDRAG))
    }
}

pub(crate) fn schedule(hwnd: HWND, window: Window, request: Request) {
    PENDING.set(Some(Pending {
        hwnd,
        window,
        request,
    }));
    if let Err(e) = crate::platform::post_host_message(RUN)
        && let Some(p) = PENDING.take()
    {
        p.request
            .drag
            .complete(DragResult::Failed(DropError::Data(e.to_string())));
    }
}
pub(super) fn cancel(window: Window) {
    if PENDING.with_borrow(|p| p.as_ref().is_some_and(|p| p.window == window))
        && let Some(p) = PENDING.take()
    {
        p.request.drag.complete(DragResult::Cancelled);
    }
}

pub(super) fn enter(
    window: Window,
    native: &IDataObject,
) -> std::result::Result<NativeDropSession, DropError> {
    // QueryInterface can re-enter. Compare canonical identities only, never
    // trust an external format id or a serialized pointer as a local offer.
    let local = if LOCAL.with_borrow(Option::is_some) {
        let id = native.cast::<IUnknown>().ok();
        LOCAL.with_borrow(|slot| {
            let (own, offer) = slot.as_ref()?;
            (own.as_raw() == id.as_ref()?.as_raw()).then(|| offer.clone())
        })
    } else {
        None
    };
    let object = DataObject::new(native.clone());
    match local {
        Some(offer) => offer.enter(window, object),
        None => NativeDropSession::prepare(window, object),
    }
}

#[implement(IDropSource)]
struct Source(Window);
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || !self.0.is_open() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & 1 == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

pub(crate) fn run() {
    let Some(mut pending) = PENDING.take() else {
        return;
    };
    let result = if crate::platform::busy(pending.hwnd) || !pending.window.is_open() {
        DragResult::Cancelled
    } else {
        RUNNING.set(true);
        let result = perform(&mut pending).unwrap_or_else(DragResult::Failed);
        drop(LOCAL.take());
        RUNNING.set(false);
        result
    };
    pending.request.drag.complete(result);
}

fn perform(p: &mut Pending) -> std::result::Result<DragResult, DropError> {
    let (data, local) = p.request.drag.materialize()?;
    if let Some((image, offset)) = preview(p) {
        let _ = initialize(data.native(), image, offset);
    }
    // SAFETY: query this thread's current input state before entering OLE.
    if !p.window.is_open() || unsafe { GetKeyState(VK_LBUTTON.0.into()) } >= 0 {
        return Ok(DragResult::Cancelled);
    }
    if let Some(local) = local {
        let id = data
            .native()
            .cast::<IUnknown>()
            .map_err(|e| DropError::Data(e.to_string()))?;
        LOCAL.set(Some((id, local)));
    }
    let source: IDropSource = Source(p.window).into();
    let mut effect = DROPEFFECT_NONE;
    // SAFETY: live apartment-local objects; no widget, script or TLS borrow
    // is held. DoDragDrop can synchronously re-enter the source window.
    let result = unsafe { DoDragDrop(data.native(), &source, DROPEFFECT_COPY, &mut effect) };
    result.ok().map_err(|e| DropError::Data(e.to_string()))?;
    Ok(if result == DRAGDROP_S_DROP && effect == DROPEFFECT_COPY {
        DragResult::Copy
    } else {
        DragResult::Cancelled
    })
}

pub(super) fn helper<T: Interface>() -> Option<T> {
    // SAFETY: the host initialized OLE on this thread. Previews are optional.
    unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) }.ok()
}

fn preview(p: &mut Pending) -> Option<(crate::Snapshot, Point)> {
    match p.request.drag.take_image(p.request.target) {
        DragImage::Bitmap(img, offset) => Some((
            crate::Snapshot {
                width: img.width,
                height: img.height,
                rgba: img.rgba,
            },
            offset,
        )),
        DragImage::Element(node) => {
            // SAFETY: DPI query only.
            let dpi = unsafe { GetDpiForWindow(p.hwnd) }.max(96) as f32 / 96.0;
            p.window
                .with_document(|doc| {
                    let rect = doc.viewport_rect_of(node)?;
                    let (snap, scale) = crate::snapshot::drag_image(doc, node, dpi)?;
                    let start = p.request.start;
                    Some((
                        snap,
                        Point::new((start.x - rect.x) * scale, (start.y - rect.y) * scale),
                    ))
                })
                .ok()?
        }
    }
}

fn initialize(data: &IDataObject, mut image: crate::Snapshot, offset: Point) -> Result<()> {
    let (w, h) = (image.width, image.height);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || image.rgba.len() != (w * h * 4) as usize {
        return Ok(());
    }
    let Some(helper) = helper::<IDragSourceHelper>() else {
        return Ok(());
    };
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    for pixel in image.rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let mut bits = std::ptr::null_mut();
    // SAFETY: top-down 32bpp DIB, exact byte count checked above. The
    // helper wants straight BGRA and owns the bitmap only on success.
    unsafe {
        let bmp = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(image.rgba.as_ptr(), bits.cast(), image.rgba.len());
        let drag = SHDRAGIMAGE {
            sizeDragImage: SIZE {
                cx: w as i32,
                cy: h as i32,
            },
            ptOffset: POINT {
                x: (offset.x.round() as i32).clamp(0, w as i32 - 1),
                y: (offset.y.round() as i32).clamp(0, h as i32 - 1),
            },
            hbmpDragImage: bmp,
            crColorKey: COLORREF(u32::MAX),
        };
        let result = helper.InitializeFromBitmap(&drag, data);
        if result.is_err() {
            let _ = DeleteObject(bmp.into());
        }
        result
    }
}
