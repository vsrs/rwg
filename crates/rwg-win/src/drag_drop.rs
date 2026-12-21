//! OLE adapter. Native drag loops never borrow AppState (ADR-0301).
pub(crate) mod source;
use rwg_engine::drag_drop::{DataObject, DropOutcome, NativeDropSession};
use rwg_engine::{Modifiers, Window};
use rwg_geom::Point;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, OleInitialize,
    OleUninitialize, RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::IDropTargetHelper;
use windows::core::{Ref, Result, implement};

pub(crate) struct OleApartment;
impl OleApartment {
    pub fn new() -> Result<Self> {
        // SAFETY: initialize this UI thread's STA before native drop targets.
        unsafe {
            OleInitialize(None)?;
        }
        Ok(Self)
    }
}
impl Drop for OleApartment {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful initialization.
        unsafe {
            OleUninitialize();
        }
    }
}

struct TargetState {
    hwnd: HWND,
    window: Window,
    closed: Cell<bool>,
    left: Cell<bool>,
    session: RefCell<Option<NativeDropSession>>,
    busy: Cell<bool>,
    helper: std::cell::OnceCell<Option<IDropTargetHelper>>,
}
thread_local! { static TARGETS: RefCell<HashMap<isize, Rc<TargetState>>> = RefCell::new(HashMap::new()); }

pub(crate) fn register(hwnd: HWND, window: Window) -> Result<()> {
    let state = Rc::new(TargetState {
        hwnd,
        window,
        closed: Cell::new(false),
        left: Cell::new(false),
        session: RefCell::new(None),
        busy: Cell::new(false),
        helper: Default::default(),
    });
    let target: IDropTarget = Target(state.clone()).into();
    // SAFETY: RegisterDragDrop keeps its own COM reference; the receiving
    // object is apartment-local and revoked before native window teardown.
    unsafe {
        RegisterDragDrop(hwnd, &target)?;
    }
    TARGETS.with(|targets| targets.borrow_mut().insert(hwnd.0 as isize, state));
    Ok(())
}

pub(crate) fn revoke(hwnd: HWND) {
    let state = TARGETS.with(|t| t.borrow_mut().remove(&(hwnd.0 as isize)));
    if let Some(state) = state {
        state.closed.set(true);
        source::cancel(state.window);
        let session = state.session.borrow_mut().take();
        if let Some(session) = session {
            session.finish(DropOutcome::WindowClosed);
        }
        // SAFETY: registry entry was removed before any re-entrant OLE work.
        unsafe {
            let _ = RevokeDragDrop(hwnd);
        }
    }
}
pub(crate) fn revoke_all() {
    let windows = TARGETS.with(|t| t.borrow().values().map(|s| s.hwnd).collect::<Vec<_>>());
    for hwnd in windows {
        revoke(hwnd);
    }
}

#[implement(IDropTarget)]
struct Target(Rc<TargetState>);

struct Busy<'a>(&'a Cell<bool>);
impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl TargetState {
    fn run(&self, effect: *mut DROPEFFECT, f: impl FnOnce() -> bool) -> Result<()> {
        if effect.is_null() {
            return Ok(());
        }
        // SAFETY: OLE supplies one in/out effect pointer for this callback.
        let allowed = unsafe { (*effect).0 & DROPEFFECT_COPY.0 != 0 };
        // SAFETY: the same live in/out pointer; refusal is the initial answer.
        unsafe {
            *effect = DROPEFFECT_NONE;
        }
        if !allowed || self.closed.get() || self.busy.replace(true) {
            return Ok(());
        }
        let _busy = Busy(&self.busy);
        // Window operations requested by DOM handlers run after the native
        // session is restored to its slot, never under that slot's borrow.
        let _turn = rwg_engine::window::platform_enter();
        if f() && !self.closed.get() {
            // SAFETY: as above; pointer remains OLE-owned for this callback.
            unsafe {
                *effect = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }
    fn point(&self, pt: &POINTL) -> Option<Point> {
        let mut point = POINT { x: pt.x, y: pt.y };
        // SAFETY: coordinate query only; a closed HWND simply refuses.
        if !unsafe { ScreenToClient(self.hwnd, &mut point) }.as_bool() {
            return None;
        }
        // SAFETY: read-only query of this target's native window.
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        Some(Point::new(point.x as f32 / scale, point.y as f32 / scale))
    }
    fn store(&self, session: NativeDropSession) -> bool {
        if self.closed.get() || !self.window.is_open() {
            session.finish(DropOutcome::WindowClosed);
            false
        } else if self.left.get() {
            session.finish(DropOutcome::Aborted);
            false
        } else {
            *self.session.borrow_mut() = Some(session);
            true
        }
    }
}
fn modifiers(keys: MODIFIERKEYS_FLAGS) -> Modifiers {
    Modifiers {
        ctrl: keys.0 & 8 != 0,
        shift: keys.0 & 4 != 0,
        alt: keys.0 & 32 != 0,
        ..Default::default()
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        source: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.0.run(effect, || {
            self.0.left.set(false);
            let old = self.0.session.borrow_mut().take();
            drop(old);
            let (Some(source), Some(pos)) = (source.as_ref(), self.0.point(pt)) else {
                return false;
            };
            let Ok(mut session) = source::enter(self.0.window, source) else {
                return false;
            };
            let accepted = session.over(pos, modifiers(keys));
            let retained = self.0.store(session);
            accepted && retained
        })?;
        if let (Some(source), Some(helper)) = (
            source.as_ref(),
            self.0.helper.get_or_init(source::helper).as_ref(),
        ) && !effect.is_null()
            && !self.0.closed.get()
        {
            // SAFETY: live OLE inputs, screen coordinates and the negotiated effect.
            unsafe {
                let _ = helper.DragEnter(self.0.hwnd, source, &screen(pt), *effect);
            }
        }
        Ok(())
    }
    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.0.run(effect, || {
            let (Some(mut session), Some(pos)) =
                (self.0.session.borrow_mut().take(), self.0.point(pt))
            else {
                return false;
            };
            let accepted = session.over(pos, modifiers(keys));
            let retained = self.0.store(session);
            accepted && retained
        })?;
        if let Some(Some(helper)) = self.0.helper.get()
            && !effect.is_null()
        {
            // SAFETY: OLE supplies the pointer throughout this callback.
            unsafe {
                let _ = helper.DragOver(&screen(pt), *effect);
            }
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        let _turn = rwg_engine::window::platform_enter();
        self.0.left.set(true);
        if let Some(Some(helper)) = self.0.helper.get() {
            // SAFETY: balances the helper's enter on this UI apartment.
            unsafe {
                let _ = helper.DragLeave();
            }
        }
        let session = self.0.session.borrow_mut().take();
        drop(session);
        Ok(())
    }
    fn Drop(
        &self,
        source: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // Even a disallowed final effect must terminate the receiving session.
        let mut session = self.0.session.borrow_mut().take();
        let result = self.0.run(effect, || {
            let (Some(source), Some(pos)) = (source.as_ref(), self.0.point(pt)) else {
                return false;
            };
            let Some(session) = session.take() else {
                return false;
            };
            session.drop_at(DataObject::new(source.clone()), pos, modifiers(keys))
        });
        if let Some(session) = session {
            session.finish(DropOutcome::Dropped { accepted: false });
        }
        if let (Some(source), Some(Some(helper))) = (source.as_ref(), self.0.helper.get())
            && !effect.is_null()
        {
            // SAFETY: final OLE inputs are live until this callback returns.
            unsafe {
                let _ = helper.Drop(source, &screen(pt), *effect);
            }
        }
        result
    }
}

fn screen(pt: &POINTL) -> POINT {
    POINT { x: pt.x, y: pt.y }
}
