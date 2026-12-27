//! The host's windows (ADR-0214): portable handles, a main window, a close
//! policy - and the [`Platform`] that makes the native windows, which the
//! engine never does itself (ADR-0008).
//!
//! A [`Window`] is a cheap handle (an index and a generation) into the UI
//! thread's window table. [`WindowBuilder::open`] makes the window's
//! [`Document`] at once (the page loaded, `on_ready` run) and queues the
//! native window; until the platform makes it the document lives here, and
//! [`Window::with_document`] / [`Window::post`] already work.
//!
//! **Operations are queued.** `open`, `close`, `request_close`, `show`,
//! `focus`, `quit` go into a queue that runs when no window procedure is on
//! the stack ([`platform_enter`] counts them): an exposed function opening a
//! window from a click handler runs inside the clicked window's procedure,
//! and making another window there would re-enter it (ADR-0067's rule, for
//! every window).
//!
//! **Closing.** A request ([`Window::request_close`], or the platform's close
//! button through [`close_requested`]) asks the window's
//! `on_close_requested`, then the application's ([`on_close_requested`]);
//! closing the main window under [`QuitWhen::MainWindowClosed`] asks every
//! other window too, and one refusal keeps them all. [`Window::close`] asks
//! nothing. When a window is gone ([`window_destroyed`]) the policy decides:
//! close the rest and end the loop, end it with the last window, or go on.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use rwg_geom::Size;

#[cfg(any(feature = "script", feature = "system-dialogs"))]
use crate::host::DocId;
use crate::{Document, DocumentRemote};

#[cfg(feature = "system-dialogs")]
pub mod system_dialogs;

/// A window of the UI thread's host (ADR-0214): a cheap handle, `Copy`. A
/// handle to a closed window stays closed - a later window never takes it
/// over.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Window {
    index: u32,
    generation: u32,
}

/// Why [`Window::with_document`] couldn't run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowError {
    /// The window is closed.
    Closed,
    /// The window's document is in use further up the stack: a handler of
    /// that window is running. [`Window::post`] works then.
    Busy,
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            WindowError::Closed => "the window is closed",
            WindowError::Busy => "the window's document is in use",
        })
    }
}

impl std::error::Error for WindowError {}

/// When the host's loop (`rwg::run`) ends (ADR-0214).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum QuitWhen {
    /// Closing the main window closes the others (each asked first, when
    /// the user closed it) and ends the loop.
    #[default]
    MainWindowClosed,
    /// The loop ends with the last window; when the main one closes, the
    /// oldest left becomes main.
    LastWindowClosed,
    /// The loop runs with no window until [`quit`].
    Explicit,
}

/// Where a `<select>`'s dropdown opens relative to the closed box
/// (ADR-0057). The default is the platform's: `Centered` on macOS (an
/// `NSPopUpButton`'s menu, ADR-0256), `Adjacent` elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectPopupPlacement {
    /// Flush against the anchor - below it, or above when it doesn't fit
    /// below but does above (a native Win32 combo box's rule).
    Adjacent,
    /// The selected row's own center lands on the anchor's center, growing
    /// both up and down from there (Windows 11's Settings-style dropdowns) -
    /// shifted just enough to stay inside the work area.
    Centered,
}

impl Default for SelectPopupPlacement {
    fn default() -> Self {
        // the engine's own tests keep one rule on every platform
        if cfg!(all(target_os = "macos", not(test))) {
            SelectPopupPlacement::Centered
        } else {
            SelectPopupPlacement::Adjacent
        }
    }
}

/// What a platform needs to make a window ([`Platform::open`]).
#[derive(Clone, Debug)]
pub struct WindowSpec {
    /// Animation scheduling for this window.
    #[cfg(feature = "vsync")]
    pub frame_pacing: crate::FramePacing,
    /// The outer size in physical px, for each axis the page doesn't size
    /// itself ([`WindowBuilder::size`]).
    pub size: Size,
    /// Whether the size the page asks for through `<html>` counts
    /// ([`WindowBuilder::size_to_content`], ADR-0187).
    pub size_to_content: bool,
    pub select_popup_placement: SelectPopupPlacement,
    /// The window it opens over: above it, off the taskbar.
    pub owner: Option<Window>,
    /// With an owner: the owner is disabled while this shows.
    pub modal: bool,
    /// The outer top-left corner in physical screen px
    /// ([`WindowBuilder::position`]); `None` centres the window.
    pub position: Option<(i32, i32)>,
    /// Open maximized ([`WindowBuilder::maximized`]): `size` and
    /// `position` are where it restores to.
    pub maximized: bool,
}

/// Where a window is and how big its page is ([`Window::placement`]) - what
/// an application saves to open it the same way next time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPlacement {
    /// The outer top-left corner in physical screen px, as
    /// [`WindowBuilder::position`] takes it. For a maximized or minimized
    /// window, where it would be restored.
    pub position: (i32, i32),
    /// The client area in DIP - the page's size, as `width` / `height` on
    /// `<html>` take it (ADR-0187). Restored size for a maximized or
    /// minimized window.
    pub size: Size,
    /// Whether it's maximized.
    pub maximized: bool,
}

impl Default for WindowSpec {
    fn default() -> Self {
        WindowSpec {
            #[cfg(feature = "vsync")]
            frame_pacing: crate::FramePacing::Vsync,
            size: Size::new(900.0, 640.0),
            size_to_content: true,
            select_popup_placement: SelectPopupPlacement::default(),
            owner: None,
            modal: false,
            position: None,
            maximized: false,
        }
    }
}

/// What makes native windows for the host (ADR-0214): `rwg-win` on Windows,
/// a test double in tests. Called only when no window procedure is on the
/// stack, never with the host's state borrowed.
pub trait Platform {
    /// Native file selection. The host must prevent re-entry into borrowed
    /// document state during a synchronous modal loop (ADR-0285).
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &self,
        _owner: Window,
        _kind: system_dialogs::FileDialogKind,
        _options: &system_dialogs::FileDialogOptions,
    ) -> system_dialogs::FileDialogResult {
        Err(system_dialogs::SystemDialogError::Unsupported)
    }
    /// Schedule native selection after the current engine call has ended.
    #[cfg(feature = "system-dialogs")]
    fn file_dialog_async(
        &self,
        _owner: Window,
        _kind: system_dialogs::FileDialogKind,
        _options: system_dialogs::FileDialogOptions,
        completion: system_dialogs::FileDialogCompletion,
    ) {
        completion(Err(system_dialogs::SystemDialogError::Unsupported));
    }
    /// Cancel requests without calling user code or opening a modal loop.
    #[cfg(feature = "system-dialogs")]
    fn cancel_file_dialog(&self, _owner: Window) {}
    /// Set a new window's document up for this platform before its page
    /// loads (how text input arrives, whether dialogs get windows of their
    /// own...). Not called for a window opened before the platform was
    /// installed: [`open`](Self::open) does it then.
    fn prepare(&self, document: &mut Document) {
        let _ = document;
    }
    /// Make `window`'s native window, showing `document`, which it owns from
    /// now on. An error closes the window.
    fn open(&self, window: Window, document: Document, spec: &WindowSpec) -> Result<(), String>;
    /// Destroy `window` now, asking nothing; [`window_destroyed`] once it
    /// and its document are gone.
    fn close(&self, window: Window);
    fn show(&self, window: Window, visible: bool);
    fn focus(&self, window: Window);
    /// Where `window` is and its page's size; `None` while it isn't shown.
    fn placement(&self, window: Window) -> Option<WindowPlacement> {
        let _ = window;
        None
    }
    /// Run `f` on `window`'s document - [`WindowError::Busy`] while that
    /// window's procedure is on the stack.
    fn with_document(
        &self,
        window: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> Result<(), WindowError>;
    /// End the platform's loop.
    fn quit(&self);
}

type CloseHook = Box<dyn FnMut(Window, &mut Document) -> bool>;
type AppCloseHook = Box<dyn FnMut(Window) -> bool>;
type ReadyHook = Box<dyn FnOnce(Window, &mut Document)>;
type ClosedHook = Box<dyn FnOnce(Window)>;
type Setup = Box<dyn FnOnce(&mut Document)>;

/// Where a window's document is.
enum Slot {
    /// Not made yet: the document is here (`None` while
    /// [`Window::with_document`] has it out).
    Pending(Option<Box<Document>>),
    /// The platform has it.
    Open,
    Closed,
}

struct Entry {
    generation: u32,
    slot: Slot,
    /// for [`crate::host::Call::window`]
    #[cfg(any(feature = "script", feature = "system-dialogs"))]
    doc: DocId,
    /// in opening order, for "the oldest left becomes main"
    opened: u64,
    spec: WindowSpec,
    remote: DocumentRemote,
    tasks: crate::LocalTasks,
    dirty: Rc<Cell<bool>>,
    on_close_requested: Option<CloseHook>,
    on_closed: Option<ClosedHook>,
    #[cfg(feature = "system-drag-drop")]
    drop_handler: Option<crate::drag_drop::HandlerSlot>,
}

enum Op {
    #[cfg(feature = "system-dialogs")]
    FileDialog(Window, u64),
    Open(Window),
    Close(Window),
    RequestClose(Window),
    Show(Window, bool),
    Focus(Window),
    Quit,
}

#[derive(Default)]
struct Windows {
    entries: Vec<Entry>,
    main: Option<Window>,
    quit_when: QuitWhen,
    on_close_requested: Option<AppCloseHook>,
    ops: VecDeque<Op>,
    /// window procedures on the stack ([`platform_enter`])
    depth: u32,
    /// the queue is running: an operation's own window messages don't run
    /// it again
    running: bool,
    platform: Option<Rc<dyn Platform>>,
    next_order: u64,
    /// closing everything to end the loop
    quitting: bool,
    /// the platform was told to quit (or would have been, with none)
    quit_requested: bool,
}

impl Windows {
    fn entry(&self, w: Window) -> Option<&Entry> {
        self.entries
            .get(w.index as usize)
            .filter(|e| e.generation == w.generation && !matches!(e.slot, Slot::Closed))
    }

    fn entry_mut(&mut self, w: Window) -> Option<&mut Entry> {
        self.entries
            .get_mut(w.index as usize)
            .filter(|e| e.generation == w.generation && !matches!(e.slot, Slot::Closed))
    }

    fn handle(&self, index: usize) -> Window {
        Window {
            index: index as u32,
            generation: self.entries[index].generation,
        }
    }

    /// The live windows, oldest first.
    fn live(&self) -> Vec<Window> {
        let mut v: Vec<(u64, Window)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !matches!(e.slot, Slot::Closed))
            .map(|(i, e)| (e.opened, self.handle(i)))
            .collect();
        v.sort_unstable_by_key(|(o, _)| *o);
        v.into_iter().map(|(_, w)| w).collect()
    }
}

thread_local! {
    static WINDOWS: RefCell<Windows> = RefCell::new(Windows::default());
}

fn with<R>(f: impl FnOnce(&mut Windows) -> R) -> R {
    WINDOWS.with(|w| f(&mut w.borrow_mut()))
}

#[cfg(feature = "system-drag-drop")]
pub(crate) fn drop_handler_slot(window: Window) -> Option<crate::drag_drop::HandlerSlot> {
    with(|w| {
        let e = w.entry_mut(window)?;
        Some(
            e.drop_handler
                .get_or_insert_with(|| {
                    Rc::new(RefCell::new(Some(crate::drag_drop::erase(
                        crate::FileDropHandler,
                    ))))
                })
                .clone(),
        )
    })
}

/// Queue `op` and run the queue if nothing is on the stack.
fn queue(op: Op) {
    with(|w| w.ops.push_back(op));
    run_pending();
}

// --- the builder ------------------------------------------------------

/// A window to open ([`Window::builder`]): its page, size, hooks; then
/// [`open`](Self::open).
#[must_use]
pub struct WindowBuilder {
    spec: WindowSpec,
    html: String,
    base_url: Option<crate::Url>,
    title: Option<String>,
    main: bool,
    setup: Vec<Setup>,
    on_ready: Option<ReadyHook>,
    on_close_requested: Option<CloseHook>,
    on_closed: Option<ClosedHook>,
    #[cfg(feature = "system-drag-drop")]
    drop_handler: Option<crate::drag_drop::HandlerSlot>,
}

impl WindowBuilder {
    /// Configure static module source-loading budgets before the page loads.
    #[cfg(feature = "script")]
    pub fn module_limits(mut self, limits: crate::ModuleLimits) -> Self {
        self.setup
            .push(Box::new(move |doc| doc.set_module_limits(limits)));
        self
    }
    /// Replace the native file-drop preparation/projection/completion hooks.
    /// The default handler accepts existing filesystem entries (ADR-0301).
    #[cfg(feature = "system-drag-drop")]
    pub fn drop_handler<H: crate::DropHandler>(mut self, handler: H) -> Self {
        self.drop_handler = Some(Rc::new(RefCell::new(Some(crate::drag_drop::erase(
            handler,
        )))));
        self
    }
    /// Register a typed native container listener before the HTML is loaded.
    /// Unlike page subscriptions, it survives load_html replacement.
    pub fn on_event(
        mut self,
        kind: impl Into<crate::EventType>,
        listener: impl FnMut(&mut crate::events::EventCtx, &mut crate::events::Event) + 'static,
    ) -> Self {
        let kind = kind.into();
        self.setup.push(Box::new(move |doc| {
            // Container Rust hooks precede page JS for the same lifecycle
            // stage, while ordinary DOM subscriptions keep propagation order.
            doc.add_window_listener(kind, true, listener);
        }));
        self
    }
    /// Choose how the host schedules animation frames. Defaults to VSync.
    #[cfg(feature = "vsync")]
    pub fn frame_pacing(mut self, pacing: crate::FramePacing) -> Self {
        self.spec.frame_pacing = pacing;
        self
    }

    /// The page the window shows.
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.html = html.into();
        self
    }

    /// Base URL for relative resource references in the supplied HTML.
    pub fn base_url(mut self, url: crate::Url) -> Self {
        self.base_url = Some(url);
        self
    }

    /// The window's title, given to the page as `document.title` would
    /// (ADR-0216); the page's own `<title>` otherwise.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The window's outer size in physical px (900 x 640 by default): the
    /// size of each axis the page doesn't size itself - its `<html>` says
    /// `auto` there, the default - and of both when
    /// [`size_to_content`](Self::size_to_content) is off (ADR-0187).
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.spec.size = Size::new(width, height);
        self
    }

    /// Whether the window takes the size its page asks for (on by default,
    /// ADR-0187). The page asks through `<html>`, each axis apart:
    ///
    /// ```css
    /// html { width: fit-content; height: fit-content; max-width: 600px }
    /// html { size: fit-content; max-width: 600px }   /* the same, ADR-0217 */
    /// ```
    ///
    /// `fit-content`, `max-content`, `min-content` or a length in px, within
    /// `<html>`'s `min-` / `max-width` / `-height`. On, an axis the page
    /// sizes takes that size, within the work area of the monitor, the
    /// frame added; an axis it leaves `auto` keeps [`size`](Self::size); a
    /// window sized by its page opens centred on the monitor (over its
    /// owner, with one). Off, the page's ask is ignored and `size` decides
    /// both axes - a window that must keep its size whatever the page.
    ///
    /// | `<html>` | on | off |
    /// |---|---|---|
    /// | `width` / `height: auto` (nothing) | `size` | `size` |
    /// | both `fit-content` | the content's size | `size` |
    /// | only `width: fit-content` | the content's width, `size`'s height | `size` |
    ///
    /// Only when the window opens: content that changes later doesn't
    /// resize it. A `body { height: 100% }` page asking `height:
    /// fit-content` asks for the whole height it may have - give such a
    /// page `body { height: auto }`.
    pub fn size_to_content(mut self, on: bool) -> Self {
        self.spec.size_to_content = on;
        self
    }

    /// Where a `<select>`'s dropdown opens (ADR-0057).
    pub fn select_popup_placement(mut self, placement: SelectPopupPlacement) -> Self {
        self.spec.select_popup_placement = placement;
        self
    }

    /// Make this the main window ([`QuitWhen`]); the first one opened is,
    /// unless another says so.
    pub fn main(mut self) -> Self {
        self.main = true;
        self
    }

    /// Open with the outer top-left corner at (`x`, `y`), physical screen
    /// px - a [`WindowPlacement::position`] saved before. The window stays
    /// within the work area of the monitor there (a monitor gone since puts
    /// it on the nearest). Without it the window opens centred: on the
    /// monitor, or over its owner.
    pub fn position(mut self, x: i32, y: i32) -> Self {
        self.spec.position = Some((x, y));
        self
    }

    /// Open maximized - a [`WindowPlacement::maximized`] saved before. The
    /// size the page asks (or [`size`](Self::size)) and the
    /// [`position`](Self::position) are where it restores to.
    pub fn maximized(mut self, on: bool) -> Self {
        self.spec.maximized = on;
        self
    }

    /// Open over `owner`: above it, off the taskbar.
    pub fn owner(mut self, owner: Window) -> Self {
        self.spec.owner = Some(owner);
        self
    }

    /// With an [`owner`](Self::owner): disable it while this shows.
    pub fn modal(mut self) -> Self {
        self.spec.modal = true;
        self
    }

    /// A CSS function for this window's document only, before the host's
    /// (ADR-0213). A name it can't take is reported to the diagnostics.
    pub fn css_function(
        mut self,
        name: impl Into<String>,
        function: impl rwg_css::functions::CssFunction + 'static,
    ) -> Self {
        let name = name.into();
        self.setup.push(Box::new(move |doc| {
            if let Err(e) = doc.register_css_function(name.clone(), function) {
                doc.diagnostics().emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    "engine.window",
                    format!("css_function {name}: {}", e.message),
                ));
            }
        }));
        self
    }

    /// Share state with native module and exposed callbacks via
    /// [`crate::host::Call::state`]. Each type has its own slot per document.
    #[cfg(feature = "native-modules")]
    pub fn state<T: 'static>(mut self, state: std::rc::Rc<T>) -> Self {
        self.setup
            .push(Box::new(move |doc| doc.set_script_state(state)));
        self
    }

    /// Register a Rust function for this window's document, before HTML loads.
    /// It overrides the engine's function at that path and survives replacement
    /// of this document's JS realm. A bad path is reported to diagnostics.
    #[cfg(feature = "script")]
    pub fn expose(
        mut self,
        path: impl Into<String>,
        f: impl Fn(&crate::host::Call, &[rwg_value::Value]) -> Result<rwg_value::Value, String>
        + 'static,
    ) -> Self {
        let path = path.into();
        self.setup.push(Box::new(move |doc| {
            if let Err(e) = doc.expose(&path, f) {
                doc.diagnostics().emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    "engine.window",
                    format!("expose {path}: {e}"),
                ));
            }
        }));
        self
    }

    /// Runs once, after HTML parsing and before the window's first
    /// frame: the place to attach listeners and take a
    /// [`Document::remote`] for other threads. External JS/CSS may still be
    /// loading; use `DOMContentLoaded` or [`Document::is_ready`] for them.
    pub fn on_ready(mut self, f: impl FnOnce(Window, &mut Document) + 'static) -> Self {
        self.on_ready = Some(Box::new(f));
        self
    }

    /// Asked when the window is to close (its close button, Alt+F4,
    /// [`Window::request_close`]); `false` keeps it open.
    pub fn on_close_requested(
        mut self,
        f: impl FnMut(Window, &mut Document) -> bool + 'static,
    ) -> Self {
        self.on_close_requested = Some(Box::new(f));
        self
    }

    /// Runs once the window is gone: the place to let go of what the
    /// application kept for it.
    pub fn on_closed(mut self, f: impl FnOnce(Window) + 'static) -> Self {
        self.on_closed = Some(Box::new(f));
        self
    }

    /// Open the window: its document is made now (the page loaded,
    /// `on_ready` run), the native window as soon as no window procedure is
    /// on the stack.
    pub fn open(self) -> Window {
        let WindowBuilder {
            spec,
            html,
            base_url,
            title,
            main,
            setup,
            on_ready,
            on_close_requested,
            on_closed,
            #[cfg(feature = "system-drag-drop")]
            drop_handler,
        } = self;
        let mut doc = Document::new();
        if let Some(p) = with(|w| w.platform.clone()) {
            p.prepare(&mut doc);
        }
        for s in setup {
            s(&mut doc);
        }
        if let Some(url) = base_url {
            doc.set_base_url(url);
        }
        doc.load_html(&html);
        if let Some(t) = &title {
            doc.set_title(t);
        }
        #[cfg(any(feature = "script", feature = "system-dialogs"))]
        let doc_id = doc.inner.borrow().doc_id;
        let entry = Entry {
            generation: 0,
            slot: Slot::Pending(None),
            #[cfg(any(feature = "script", feature = "system-dialogs"))]
            doc: doc_id,
            opened: 0,
            spec,
            remote: doc.remote(),
            tasks: doc.local_tasks.clone(),
            dirty: doc.dirty_flag.clone(),
            on_close_requested,
            on_closed,
            #[cfg(feature = "system-drag-drop")]
            drop_handler,
        };
        let window = with(|w| {
            let order = w.next_order;
            w.next_order += 1;
            let index = match w
                .entries
                .iter()
                .position(|e| matches!(e.slot, Slot::Closed))
            {
                Some(i) => {
                    let generation = w.entries[i].generation + 1;
                    w.entries[i] = Entry {
                        generation,
                        opened: order,
                        ..entry
                    };
                    i
                }
                None => {
                    w.entries.push(Entry {
                        opened: order,
                        ..entry
                    });
                    w.entries.len() - 1
                }
            };
            let window = w.handle(index);
            if main || w.main.is_none() {
                w.main = Some(window);
            }
            window
        });
        if let Some(ready) = on_ready {
            ready(window, &mut doc);
        }
        with(|w| {
            if let Some(e) = w.entry_mut(window) {
                e.slot = Slot::Pending(Some(Box::new(doc)));
            }
        });
        queue(Op::Open(window));
        window
    }
}

// --- the handle -------------------------------------------------------

impl Window {
    /// A window to configure and [`open`](WindowBuilder::open).
    pub fn builder() -> WindowBuilder {
        WindowBuilder {
            spec: WindowSpec::default(),
            html: String::new(),
            base_url: None,
            title: None,
            main: false,
            setup: Vec::new(),
            on_ready: None,
            on_close_requested: None,
            on_closed: None,
            #[cfg(feature = "system-drag-drop")]
            drop_handler: None,
        }
    }

    /// Whether the window is still open (or about to be).
    pub fn is_open(self) -> bool {
        with(|w| w.entry(self).is_some())
    }

    /// Close the window, asking nothing.
    pub fn close(self) {
        queue(Op::Close(self));
    }

    /// Close the window as its close button would: its `on_close_requested`
    /// and the application's are asked first.
    pub fn request_close(self) {
        queue(Op::RequestClose(self));
    }

    pub fn show(self) {
        queue(Op::Show(self, true));
    }

    pub fn hide(self) {
        queue(Op::Show(self, false));
    }

    /// Bring the window to the front, with the keyboard.
    pub fn focus(self) {
        queue(Op::Focus(self));
    }

    /// Make this the main window ([`QuitWhen`]).
    pub fn set_main(self) {
        with(|w| {
            if w.entry(self).is_some() {
                w.main = Some(self);
            }
        });
    }

    pub fn is_main(self) -> bool {
        with(|w| w.main == Some(self) && w.entry(self).is_some())
    }

    /// Give the window's document a title ([`Document::set_title`],
    /// ADR-0216); the window follows.
    pub fn set_title(self, title: impl Into<String>) {
        let title = title.into();
        self.post(move |doc| doc.set_title(&title));
    }

    /// Run `f` on the window's document at the start of its next frame -
    /// from anywhere on the UI thread, a handler of this very window
    /// included. Dropped when the window is closed.
    pub fn post(self, f: impl FnOnce(&mut Document) + 'static) {
        let Some((tasks, dirty)) =
            with(|w| w.entry(self).map(|e| (e.tasks.clone(), e.dirty.clone())))
        else {
            return;
        };
        tasks.borrow_mut().push(Box::new(f));
        dirty.set(true);
        crate::host::wake();
    }

    /// Run `f` on the window's document now. [`WindowError::Busy`] while a
    /// handler of this window is running further up the stack -
    /// [`post`](Self::post) then.
    pub fn with_document<R>(self, f: impl FnOnce(&mut Document) -> R) -> Result<R, WindowError> {
        enum Where {
            Here(Box<Document>),
            Platform(Rc<dyn Platform>),
        }
        let at = with(|w| {
            let platform = w.platform.clone();
            let e = w.entry_mut(self).ok_or(WindowError::Closed)?;
            match &mut e.slot {
                Slot::Pending(doc) => doc.take().map(Where::Here).ok_or(WindowError::Busy),
                Slot::Open => platform.map(Where::Platform).ok_or(WindowError::Closed),
                Slot::Closed => Err(WindowError::Closed),
            }
        })?;
        match at {
            Where::Here(mut doc) => {
                let r = f(&mut doc);
                with(|w| {
                    if let Some(e) = w.entry_mut(self)
                        && let Slot::Pending(slot) = &mut e.slot
                    {
                        *slot = Some(doc);
                    }
                });
                Ok(r)
            }
            Where::Platform(p) => {
                let mut f = Some(f);
                let mut out = None;
                p.with_document(self, &mut |doc| {
                    if let Some(f) = f.take() {
                        out = Some(f(doc));
                    }
                })?;
                out.ok_or(WindowError::Busy)
            }
        }
    }

    /// Where the window is and its page's size, to save and open it the
    /// same way next time ([`WindowBuilder::position`], and the page's
    /// `size`). `None` before the platform shows it and once it's closed.
    pub fn placement(self) -> Option<WindowPlacement> {
        let platform = with(|w| {
            matches!(w.entry(self).map(|e| &e.slot), Some(Slot::Open))
                .then(|| w.platform.clone())
                .flatten()
        })?;
        platform.placement(self)
    }

    /// A `Send` handle on the window's document for other threads
    /// ([`DocumentRemote`]); `None` once it's closed.
    pub fn remote(self) -> Option<DocumentRemote> {
        with(|w| w.entry(self).map(|e| e.remote.clone()))
    }
}

/// The main window ([`QuitWhen`]), if one is open.
pub fn main_window() -> Option<Window> {
    with(|w| w.main.filter(|m| w.entry(*m).is_some()))
}

/// The open windows, oldest first.
pub fn windows() -> Vec<Window> {
    with(|w| w.live())
}

/// Notify every live window on this UI thread, without reading clipboard data.
/// A provider can run a nested message loop during a paste or a delayed read.
/// Queue the event until the document is available again.
#[cfg(feature = "clipboard-watch")]
pub fn clipboard_changed() {
    for window in windows() {
        window.post(|doc| {
            let event = crate::events::Event::new(crate::EventKind::ClipboardChange, doc.body());
            doc.dispatch_event(event.not_cancelable());
        });
    }
}

/// When the loop ends ([`QuitWhen::MainWindowClosed`] by default).
pub fn set_quit_when(when: QuitWhen) {
    with(|w| w.quit_when = when);
}

/// Close every window, asking nothing, and end the loop.
pub fn quit() {
    queue(Op::Quit);
}

/// Asked after a window's own `on_close_requested` whenever one is to
/// close; `false` keeps it open.
pub fn on_close_requested(f: impl FnMut(Window) -> bool + 'static) {
    with(|w| w.on_close_requested = Some(Box::new(f)));
}

/// The window showing the document `doc`, for [`crate::host::Call`].
#[cfg(any(feature = "script", feature = "system-dialogs"))]
pub(crate) fn window_of(doc: DocId) -> Option<Window> {
    with(|w| {
        w.entries
            .iter()
            .position(|e| e.doc == doc && !matches!(e.slot, Slot::Closed))
            .map(|i| w.handle(i))
    })
}

// --- for platforms ----------------------------------------------------

/// Install the platform that makes the windows, and make the ones already
/// opened.
pub fn set_platform(platform: Rc<dyn Platform>) {
    with(|w| w.platform = Some(platform));
    run_pending();
}

/// Marks a window procedure on the stack while it lives: the queue waits
/// for the last one to end, and runs then.
pub struct PlatformGuard(());

impl Drop for PlatformGuard {
    fn drop(&mut self) {
        let outer = with(|w| {
            w.depth -= 1;
            w.depth == 0
        });
        if outer {
            run_pending();
        }
    }
}

/// A window procedure starts: hold the guard for as long as it runs.
pub fn platform_enter() -> PlatformGuard {
    with(|w| w.depth += 1);
    PlatformGuard(())
}

/// Whether the platform was told to end its loop ([`Platform::quit`]).
pub fn quit_requested() -> bool {
    with(|w| w.quit_requested)
}

/// A platform's loop starts: forget an earlier loop's end. `false` when
/// there's nothing to run - no window, and the loop wouldn't wait for one
/// ([`QuitWhen::Explicit`] would).
pub fn start_loop() -> bool {
    with(|w| {
        w.quitting = false;
        w.quit_requested = false;
        !w.live().is_empty() || w.quit_when == QuitWhen::Explicit
    })
}

/// Run the queued operations, when no window procedure is on the stack.
pub fn run_pending() {
    #[cfg(feature = "system-dialogs")]
    system_dialogs::run_completions();
    loop {
        let next = with(|w| {
            if w.depth > 0 || w.running {
                return None;
            }
            let platform = w.platform.clone();
            // without a platform only what needs none runs
            let i = w.ops.iter().position(|op| {
                #[cfg(feature = "system-dialogs")]
                if let Op::FileDialog(owner, _) = op {
                    return platform.is_some()
                        && !matches!(w.entry(*owner).map(|e| &e.slot), Some(Slot::Pending(_)));
                }
                platform.is_some()
                    || matches!(op, Op::Quit)
                    || matches!(op, Op::Close(win) | Op::RequestClose(win)
                        if matches!(w.entry(*win).map(|e| &e.slot), Some(Slot::Pending(_))))
            })?;
            let op = w.ops.remove(i)?;
            w.running = true;
            Some((op, platform))
        });
        let Some((op, platform)) = next else { return };
        execute(op, platform.as_ref());
        with(|w| w.running = false);
    }
}

fn execute(op: Op, platform: Option<&Rc<dyn Platform>>) {
    match op {
        #[cfg(feature = "system-dialogs")]
        Op::FileDialog(owner, token) => system_dialogs::start_async(owner, token, platform),
        Op::Open(win) => {
            let Some(p) = platform else { return };
            let doc = with(|w| match w.entry_mut(win).map(|e| &mut e.slot) {
                Some(slot @ Slot::Pending(Some(_))) => {
                    let Slot::Pending(doc) = std::mem::replace(slot, Slot::Open) else {
                        unreachable!()
                    };
                    doc.map(|d| (d, w.entry(win).unwrap().spec.clone()))
                }
                _ => None,
            });
            let Some((doc, spec)) = doc else { return };
            if let Err(e) = p.open(win, *doc, &spec) {
                crate::host::diagnostics_handle().emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    "engine.window",
                    format!("a window couldn't open: {e}"),
                ));
                window_destroyed(win);
            }
        }
        Op::Close(win) => close_now(win, platform),
        Op::RequestClose(win) => {
            let pending = with(|w| match w.entry_mut(win).map(|e| &mut e.slot) {
                Some(Slot::Pending(doc)) => Some(doc.take()),
                Some(_) => None,
                None => Some(None),
            });
            let approved = match pending {
                // closed already, or its document out
                Some(None) => false,
                Some(Some(mut doc)) => {
                    let ok = close_requested_for(win, &mut doc, crate::UnloadReason::Code);
                    with(|w| {
                        if let Some(Entry {
                            slot: Slot::Pending(slot),
                            ..
                        }) = w.entry_mut(win)
                        {
                            *slot = Some(doc);
                        }
                    });
                    ok
                }
                None => {
                    let Some(p) = platform else { return };
                    let mut ok = false;
                    let asked = p.with_document(win, &mut |doc| {
                        ok = close_requested_for(win, doc, crate::UnloadReason::Code)
                    });
                    asked.is_ok() && ok
                }
            };
            if approved {
                close_now(win, platform);
            }
        }
        Op::Show(win, visible) => {
            if let Some(p) = platform {
                p.show(win, visible);
            }
        }
        Op::Focus(win) => {
            if let Some(p) = platform {
                p.focus(win);
            }
        }
        Op::Quit => {
            let live = with(|w| {
                w.quitting = true;
                w.live()
            });
            if live.is_empty() {
                end_loop(platform);
            }
            for win in live {
                close_now(win, platform);
            }
        }
    }
}

/// Close `win` asking nothing: the platform's window, or a document not
/// shown yet.
fn close_now(win: Window, platform: Option<&Rc<dyn Platform>>) {
    #[cfg(feature = "system-dialogs")]
    system_dialogs::cancel_owner(win);
    let pending = with(|w| match w.entry_mut(win) {
        Some(Entry {
            slot: Slot::Pending(doc),
            ..
        }) => Some(doc.take()),
        _ => None,
    });
    match pending {
        Some(doc) => {
            if let Some(mut doc) = doc {
                doc.finish_unload(crate::UnloadReason::Code);
                drop(doc);
            }
            window_destroyed(win);
        }
        None => {
            if with(|w| w.entry(win).is_some())
                && let Some(p) = platform
            {
                let _ =
                    p.with_document(win, &mut |doc| doc.finish_unload(crate::UnloadReason::Code));
                p.close(win);
            }
        }
    }
}

fn end_loop(platform: Option<&Rc<dyn Platform>>) {
    with(|w| w.quit_requested = true);
    if let Some(p) = platform {
        p.quit();
    }
}

/// `win` is to close - the platform's close button, or
/// [`Window::request_close`]: ask its `on_close_requested`, the
/// application's, and when it's the main window under
/// [`QuitWhen::MainWindowClosed`], every other window the same way. `true`:
/// close it (the others, then, are closed with it).
pub fn close_requested(win: Window, doc: &mut Document) -> bool {
    close_requested_for(win, doc, crate::UnloadReason::Chrome)
}

fn close_requested_for(win: Window, doc: &mut Document, reason: crate::UnloadReason) -> bool {
    if !ask(win, doc, reason) {
        return false;
    }
    let (closes_all, others, platform) = with(|w| {
        (
            w.main == Some(win) && w.quit_when == QuitWhen::MainWindowClosed,
            w.live()
                .into_iter()
                .filter(|o| *o != win)
                .collect::<Vec<_>>(),
            w.platform.clone(),
        )
    });
    if !closes_all {
        doc.finish_unload(reason);
        return true;
    }
    for other in &others {
        let ok = match other.take_pending() {
            Some(Ok(mut doc)) => {
                let ok = ask(*other, &mut doc, reason);
                other.put_back(doc);
                ok
            }
            // shown by the platform: asked there; busy: not asked
            _ => match &platform {
                Some(p) => {
                    let mut ok = true;
                    let _ = p.with_document(*other, &mut |d| ok = ask(*other, d, reason));
                    ok
                }
                None => true,
            },
        };
        if !ok {
            return false;
        }
    }
    with(|w| w.quitting = true);
    for other in &others {
        let _ = other.with_document(|d| d.finish_unload(reason));
    }
    doc.finish_unload(reason);
    for other in others {
        queue(Op::Close(other));
    }
    true
}

impl Window {
    /// A pending window's document, taken out (put it back with
    /// [`Self::put_back`]); `None` when the platform has it.
    fn take_pending(self) -> Option<Result<Box<Document>, WindowError>> {
        with(|w| match w.entry_mut(self).map(|e| &mut e.slot) {
            Some(Slot::Pending(doc)) => Some(doc.take().ok_or(WindowError::Busy)),
            _ => None,
        })
    }

    fn put_back(self, doc: Box<Document>) {
        with(|w| {
            if let Some(Entry {
                slot: Slot::Pending(slot),
                ..
            }) = w.entry_mut(self)
            {
                *slot = Some(doc);
            }
        });
    }
}

/// `win`'s own hook, then the application's - neither run with the table
/// borrowed.
fn ask(win: Window, doc: &mut Document, reason: crate::UnloadReason) -> bool {
    let own = with(|w| w.entry_mut(win).and_then(|e| e.on_close_requested.take()));
    let mut ok = true;
    if let Some(mut hook) = own {
        ok = hook(win, doc);
        with(|w| {
            if let Some(e) = w.entry_mut(win) {
                e.on_close_requested = Some(hook);
            }
        });
    }
    if !ok {
        return false;
    }
    let app = with(|w| w.on_close_requested.take());
    if let Some(mut hook) = app {
        ok = hook(win);
        with(|w| {
            if w.on_close_requested.is_none() {
                w.on_close_requested = Some(hook);
            }
        });
    }
    ok && doc.request_unload(reason)
}

/// The platform's window `win` is gone, its document dropped: run its
/// `on_closed`, then the close policy - close the rest and end the loop,
/// end it with the last window, or go on with another main window. Cached
/// resources no live document uses go, unless that was the last window
/// (ADR-0215).
pub fn window_destroyed(win: Window) {
    #[cfg(feature = "system-dialogs")]
    system_dialogs::cancel_owner(win);
    let Some((on_closed, was_main, live, quitting, when, platform)) = with(|w| {
        let e = w.entry_mut(win)?;
        e.slot = Slot::Closed;
        let on_closed = e.on_closed.take();
        e.on_close_requested = None;
        #[cfg(feature = "system-drag-drop")]
        {
            e.drop_handler = None;
        }
        let was_main = w.main == Some(win);
        let live = w.live();
        Some((
            on_closed,
            was_main,
            live,
            w.quitting,
            w.quit_when,
            w.platform.clone(),
        ))
    }) else {
        return;
    };
    if !live.is_empty() {
        crate::host::purge_unused_resources();
    }
    if let Some(f) = on_closed {
        f(win);
    }
    let main_goes_to_oldest = || {
        with(|w| {
            if w.main == Some(win) {
                w.main = w.live().first().copied();
            }
        })
    };
    if quitting {
        if live.is_empty() {
            end_loop(platform.as_ref());
        }
        return;
    }
    match when {
        QuitWhen::MainWindowClosed if was_main => {
            with(|w| w.quitting = true);
            if live.is_empty() {
                end_loop(platform.as_ref());
            }
            for other in live {
                queue(Op::Close(other));
            }
        }
        QuitWhen::LastWindowClosed if live.is_empty() => end_loop(platform.as_ref()),
        _ => main_goes_to_oldest(),
    }
}
