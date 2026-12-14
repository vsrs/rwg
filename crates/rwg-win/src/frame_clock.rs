//! One blocking waiter per active output, shared by windows on this UI
//! thread. It owns no UI state. An empty channel sleeps indefinitely.
//! A ticket is unique across HWND reuse, hiding and monitor changes.

use rwg_diagnostics::{Diagnostic, DiagnosticLevel};
use rwg_engine::{Document, FramePacing};
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Sender},
    },
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, STATUS_GRAPHICS_PRESENT_OCCLUDED, WPARAM},
        Graphics::{
            Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput},
            Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow, RDW_INTERNALPAINT, RedrawWindow},
        },
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Power::{
                HPOWERNOTIFY, RegisterPowerSettingNotification, UnregisterPowerSettingNotification,
            },
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
        },
        UI::WindowsAndMessaging::{DEVICE_NOTIFY_WINDOW_HANDLE, IsIconic, PostMessageW, WM_APP},
    },
    core::{s, w},
};

pub(crate) const TICK: u32 = WM_APP + 5;
const SLEEP: isize = 1;
const FAILED: isize = 2;

type Wait = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;

fn compositor() -> Option<Wait> {
    static WAIT: OnceLock<Option<Wait>> = OnceLock::new();
    *WAIT.get_or_init(|| {
        // SAFETY: pin the system DLL for process lifetime. The signature
        // matches dcomp.h. Older Windows has no such export.
        unsafe {
            let dll = LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let f = GetProcAddress(dll, s!("DCompositionWaitForCompositorClock"))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                Wait,
            >(f))
        }
    })
}

fn output(monitor: usize) -> Option<IDXGIOutput> {
    // SAFETY: DXGI objects are created, used and dropped by the waiter.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        for i in 0.. {
            let adapter = factory.EnumAdapters1(i).ok()?;
            for j in 0.. {
                let Ok(out) = adapter.EnumOutputs(j) else {
                    break;
                };
                if out.GetDesc().is_ok_and(|d| d.Monitor.0 as usize == monitor) {
                    return Some(out);
                }
            }
        }
        None
    }
}

fn wait(
    clock: &mut Option<Wait>,
    out: &mut Option<IDXGIOutput>,
    monitor: usize,
    restart: bool,
) -> isize {
    // When the desktop has gone quiet the compositor can be waiting
    // for the first new presentation itself. Bootstrap that presentation
    // from the output, then follow the compositor during the animation.
    if restart && clock.is_some() && vblank(out, monitor) {
        return 0;
    }
    if let Some(f) = *clock {
        // SAFETY: no additional handles. Bound a stalled wait without
        // delaying window teardown (the UI never joins this thread).
        match unsafe { f(0, std::ptr::null(), 50) } {
            0 => return 0,
            n if n == STATUS_GRAPHICS_PRESENT_OCCLUDED.0 as u32 => return SLEEP,
            _ => *clock = None,
        }
    }
    if vblank(out, monitor) { 0 } else { FAILED }
}

fn vblank(out: &mut Option<IDXGIOutput>, monitor: usize) -> bool {
    for _ in 0..2 {
        if out.is_none() {
            *out = output(monitor);
        }
        if out.as_ref().is_some_and(|o| {
            // SAFETY: this worker owns the output. Re-enumerate on device loss.
            unsafe { o.WaitForVBlank() }.is_ok()
        }) {
            return true;
        }
        *out = None;
    }
    false
}

struct Request {
    hwnd: usize,
    ticket: usize,
    failed: Arc<AtomicUsize>,
}
type Worker = Sender<Request>;

fn worker(monitor: usize) -> Option<Rc<Worker>> {
    thread_local! {
        static WORKERS: RefCell<HashMap<usize, Weak<Worker>>> = RefCell::default();
    }
    WORKERS.with_borrow_mut(|workers| {
        if let Some(w) = workers.get(&monitor).and_then(Weak::upgrade) {
            return Some(w);
        }
        workers.retain(|_, worker| worker.strong_count() != 0);
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("rwg-vsync".into())
            .spawn(move || {
                let mut clock = compositor();
                let mut out = None;
                let mut pending = Vec::new();
                let mut last: Option<std::time::Instant> = None;
                while let Ok(first) = rx.recv() {
                    let restart =
                        last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(100));
                    let status = wait(&mut clock, &mut out, monitor, restart);
                    last = Some(std::time::Instant::now());
                    // Drain before posting: a fast window must not receive the
                    // same display tick twice by rearming during delivery.
                    pending.push(first);
                    pending.extend(rx.try_iter());
                    for r in pending.drain(..) {
                        // SAFETY: scalar notification only. A stale HWND fails
                        // or its new owner rejects the old ticket.
                        unsafe {
                            if PostMessageW(
                                Some(HWND(r.hwnd as _)),
                                TICK,
                                WPARAM(r.ticket),
                                LPARAM(status),
                            )
                            .is_err()
                            {
                                // A full posted-message queue must not strand the
                                // ticket. An internal paint is a separate wake path.
                                r.failed.store(r.ticket, Ordering::Release);
                                let _ = RedrawWindow(
                                    Some(HWND(r.hwnd as _)),
                                    None,
                                    None,
                                    RDW_INTERNALPAINT,
                                );
                            }
                        }
                    }
                }
            })
            .ok()?;
        let w = Rc::new(tx);
        workers.insert(monitor, Rc::downgrade(&w));
        Some(w)
    })
}

#[derive(Default)]
pub(crate) struct Clock {
    pub pacing: FramePacing,
    pub hidden: bool,
    asleep: bool,
    monitor: usize,
    worker: Option<Rc<Worker>>,
    pending: Option<usize>,
    // Per binding, so a failed delivery from an old monitor cannot
    // overwrite a failure for the active window.
    failed: Option<Arc<AtomicUsize>>,
    ready: bool,
    pub painting: bool,
    power: Option<Power>,
}

impl Clock {
    pub fn new(pacing: FramePacing) -> Self {
        Self {
            pacing,
            ..Self::default()
        }
    }

    pub fn reset(&mut self) {
        self.asleep = false;
        self.pending = None;
        self.ready = false;
        self.worker = None;
        self.failed = None;
    }

    fn fail(&mut self, doc: &Document) {
        self.pacing = FramePacing::Timer;
        self.reset();
        doc.diagnostics().emit(Diagnostic::new(
            DiagnosticLevel::Warn,
            "win.vsync",
            "Display clock unavailable. Using the animation timer.",
        ));
    }

    fn queue_paint(&mut self, hwnd: HWND, doc: &Document) {
        // SAFETY: request one low-priority WM_PAINT, without invalidating
        // pixels or sending a synchronous paint. Input gets priority.
        self.ready = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INTERNALPAINT) }.as_bool();
        if !self.ready {
            self.fail(doc);
        }
    }

    pub fn receive(&mut self, hwnd: HWND, doc: &Document, ticket: usize, status: isize) {
        if self.pending != Some(ticket) {
            return;
        }
        self.pending = None;
        match status {
            0 => self.queue_paint(hwnd, doc),
            SLEEP => self.asleep = true,
            _ => self.fail(doc),
        }
    }

    fn recover_delivery(&mut self, doc: &Document) -> bool {
        if let (Some(ticket), Some(failed)) = (self.pending, &self.failed)
            && failed.load(Ordering::Acquire) == ticket
        {
            self.fail(doc);
            return true;
        }
        false
    }

    pub fn begin_paint(&mut self, doc: &Document) -> bool {
        if self.recover_delivery(doc) {
            self.ready = true;
        }
        self.painting = std::mem::take(&mut self.ready);
        self.painting
    }

    pub fn finish_paint(&mut self) {
        self.painting = false;
    }

    /// A pending request on a previous output must not update this one.
    pub fn moved(&mut self, hwnd: HWND) -> bool {
        if self.worker.is_none() {
            return false;
        }
        // SAFETY: the UI thread passes the window being moved.
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        if self.monitor == monitor.0 as usize {
            return false;
        }
        self.reset();
        true
    }

    /// True only when the legacy timer must provide continuous frames.
    pub fn sync(&mut self, hwnd: HWND, doc: &Document) -> bool {
        if self.painting {
            return false;
        }
        // SAFETY: query this live window on its owner thread.
        let minimized = unsafe { IsIconic(hwnd) }.as_bool();
        if self.hidden || minimized || !(doc.animating() || doc.needs_pump()) {
            self.pending = None;
            self.ready = false;
            return false;
        }
        if self.recover_delivery(doc) {
            return true;
        }
        if self.asleep || self.ready || self.pending.is_some() {
            return false;
        }
        match self.pacing {
            FramePacing::Timer => return true,
            FramePacing::Uncapped => self.queue_paint(hwnd, doc),
            FramePacing::Vsync => {
                if self.power.is_none() {
                    // SAFETY: handle registered for the lifetime of this clock.
                    let registration = unsafe {
                        RegisterPowerSettingNotification(
                            HANDLE(hwnd.0),
                            &GUID_CONSOLE_DISPLAY_STATE,
                            DEVICE_NOTIFY_WINDOW_HANDLE,
                        )
                    };
                    let Ok(handle) = registration else {
                        // Without a wake on display-on, an occluded clock
                        // could leave the window asleep indefinitely.
                        self.fail(doc);
                        return true;
                    };
                    self.power = Some(Power(handle));
                }
                // SAFETY: no pointers retained. Monitor identity is opaque.
                let monitor =
                    unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }.0 as usize;
                if self.worker.is_none() || self.monitor != monitor {
                    self.monitor = monitor;
                    self.worker = worker(monitor);
                    self.failed = None;
                }
                static NEXT: AtomicUsize = AtomicUsize::new(1);
                let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
                let request = Request {
                    hwnd: hwnd.0 as usize,
                    ticket,
                    failed: self.failed.get_or_insert_with(Default::default).clone(),
                };
                if self
                    .worker
                    .as_ref()
                    .is_some_and(|w| w.send(request).is_ok())
                {
                    self.pending = Some(ticket);
                } else {
                    self.fail(doc);
                }
            }
        }
        self.pacing == FramePacing::Timer
    }
}

struct Power(HPOWERNOTIFY);
impl Drop for Power {
    fn drop(&mut self) {
        // SAFETY: unregister this clock's sole registration once.
        unsafe {
            let _ = UnregisterPowerSettingNotification(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_slow_paint_does_not_accumulate_another_tick() {
        let mut clock = Clock {
            ready: true,
            ..Default::default()
        };
        let mut doc = Document::new();
        assert!(clock.begin_paint(&doc));
        assert!(!clock.ready);
        doc.animate(|_, _| true);
        // No HWND is accessed while the current paint owns the clock.
        assert!(!clock.sync(HWND::default(), &doc));
        assert!(clock.pending.is_none());
        clock.finish_paint();
        assert!(!clock.begin_paint(&doc));
    }

    #[test]
    fn missed_ticket_falls_back_to_timer_on_the_next_paint() {
        let d = Document::new();
        let failed = Arc::new(AtomicUsize::new(5));
        let mut clock = Clock {
            pending: Some(6),
            failed: Some(failed.clone()),
            ..Default::default()
        };
        assert!(!clock.begin_paint(&d));
        assert_eq!(clock.pending, Some(6));
        failed.store(6, Ordering::Release);
        assert!(clock.begin_paint(&d));
        assert_eq!(clock.pacing, FramePacing::Timer);
        assert!(clock.pending.is_none());
        clock.finish_paint();
        assert!(!clock.begin_paint(&d));
    }

    #[test]
    fn closing_or_rebinding_discards_late_notifications() {
        let d = Document::new();
        let mut clock = Clock {
            pending: Some(5),
            ..Default::default()
        };
        clock.reset();
        clock.pending = Some(6);
        clock.receive(HWND::default(), &d, 5, FAILED);
        assert_eq!(clock.pending, Some(6));
        assert_eq!(clock.pacing, FramePacing::Vsync);
        clock.receive(HWND::default(), &d, 6, SLEEP);
        assert!(clock.asleep);
        assert!(!clock.begin_paint(&d));
        clock.reset();
        assert!(!clock.asleep);
    }
}
