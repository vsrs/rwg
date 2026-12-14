//! Views in windows of their own (ADR-0254), as `rwg-win` shows them
//! (ADR-0188, ADR-0222, ADR-0223): a `<dialog>` opened with
//! `showModal({ window: true })`, a `<select>`'s `<rwg-picker>`, a hover
//! tip's `<rwg-tip>`. The element stays in the page's one document, which
//! the page's window owns; the view's window draws the view's display list
//! with a renderer of its own, and its `RwgView` routes its input back to
//! that document, the pointer in the view's own coordinates
//! (`Document::set_pointer_view`).
//!
//! - **A dialog** is a titled window over its owner, centred on it, as
//!   big as its content; a modal one blocks the owner (ADR-0246). Its
//!   close button asks the dialog to close (`view_close_requested`).
//! - **A dropdown** is a borderless, non-activating panel at the pop-up
//!   menu level: the `<select>` keeps the keyboard. It is placed as
//!   `rwg-win` places it (`SelectPopupPlacement`). A press or a wheel
//!   anywhere else in the app - a local event monitor sees them all, in
//!   whichever window - or the owner losing the key closes it; the press
//!   that closes it goes no further, as a menu's doesn't.
//! - **A tip** is a borderless panel under the pointer that ignores the
//!   mouse, sized by `Document::fit_tip`; `tooltip` decides when.
//!
//! Panels are transparent with the system's shadow; the view's layer
//! rounds their corners, as macOS's menus and tips are.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventMask, NSPanel, NSWindow, NSWindowOrderingMode,
    NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use rwg_dom::NodeId;
use rwg_engine::ViewRequest;
use rwg_geom::{Rect, Size};

use crate::render::Renderer;
use crate::view::RwgView;
use crate::window::WindowState;

/// What a view's window shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ViewKind {
    Dialog { modal: bool },
    Picker { serial: u64 },
    Popup { serial: u64 },
    Tip,
}

/// What a view window's `RwgView` shows: `root` of `owner`'s document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ViewTarget {
    pub(crate) owner: rwg_engine::Window,
    pub(crate) root: NodeId,
    pub(crate) kind: ViewKind,
}

/// A view's window, in its owner's [`WindowState::views`].
pub(crate) struct ViewEntry {
    pub(crate) root: NodeId,
    pub(crate) kind: ViewKind,
    pub(crate) view: Retained<RwgView>,
    pub(crate) window: Retained<NSWindow>,
    renderer: Option<Renderer>,
    /// a dropdown's watch for presses elsewhere
    monitor: Option<Retained<AnyObject>>,
    pub(crate) initial_pointer: Option<NSPoint>,
    /// VoiceOver's adapter for the view's tree
    #[cfg(feature = "a11y")]
    pub(crate) a11y: Option<crate::a11y::A11y>,
}

/// Rounded corners of a dropdown and of a tip, as macOS's own.
const PICKER_RADIUS: f64 = 10.0;
const TIP_RADIUS: f64 = 4.0;
/// Gap between the pointer's hotspot and a tip's top edge: about an arrow
/// cursor's height.
const CURSOR_GAP: f64 = 20.0;

fn keyboard_pointer(doc: &rwg_engine::Document, root: NodeId) -> Option<NSPoint> {
    let dom = doc.dom();
    dom.descendants_iter(root)
        .any(|n| dom.has_state(n, rwg_dom::StateKind::KeyboardHover))
        .then(NSEvent::mouseLocation)
}

impl WindowState {
    /// The VoiceOver adapter of the page's window (`None`) or of `root`'s.
    #[cfg(feature = "a11y")]
    pub(crate) fn a11y_of(&mut self, root: Option<NodeId>) -> Option<&mut crate::a11y::A11y> {
        match root {
            None => self.a11y.as_mut(),
            Some(r) => self.views.iter_mut().find(|e| e.root == r)?.a11y.as_mut(),
        }
    }

    /// Draw `root`'s view into its window.
    pub(crate) fn render_view(&mut self, root: NodeId) {
        let Some(e) = self.views.iter_mut().find(|e| e.root == root) else {
            return;
        };
        let b = e.view.bounds().size;
        let size = Size::new(b.width as f32, b.height as f32);
        if size.w < 1.0 || size.h < 1.0 {
            return;
        }
        let scale = e.view.backing_scale();
        // a new one when there's none, or the bitmap couldn't be resized
        let keep = match &mut e.renderer {
            Some(r) => r.resize(size, scale),
            None => false,
        };
        if !keep {
            let target = e
                .window
                .colorSpace()
                .and_then(|c| c.CGColorSpace())
                .map(|c| objc2_core_foundation::Type::retain(&*c));
            e.renderer = Renderer::new_in(size, scale, target);
        }
        let (Some(r), Some(list)) = (&mut e.renderer, self.doc.view_display_list(root)) else {
            return;
        };
        let background = if matches!(e.kind, ViewKind::Popup { .. }) {
            self.doc
                .computed_style(root)
                .map_or(self.doc.background(), |s| s.background_color)
        } else {
            self.doc.background()
        };
        r.render(background, list, None, None);
        let image = r.image();
        e.view.show(image.as_deref());
    }

    /// Draw every view's window: their lists were painted again.
    pub(crate) fn render_views(&mut self) {
        let roots: Vec<NodeId> = self.views.iter().map(|e| e.root).collect();
        for root in roots {
            self.render_view(root);
        }
    }
}

/// Open or close a view's window for `owner`, the page's view - made
/// from its deferred calls, its state free (AppKit may call back).
pub(crate) fn apply(owner: &RwgView, req: ViewRequest) {
    match req {
        ViewRequest::Open { root, title, modal } => open_dialog(owner, root, &title, modal),
        ViewRequest::Picker {
            root,
            anchor,
            serial,
        } => open_picker(owner, root, anchor, serial),
        ViewRequest::Popup {
            root,
            anchor,
            serial,
        } => open_popup(owner, root, anchor, serial),
        ViewRequest::PopupClose { root, serial } => close_instance(owner, root, Some(serial)),
        ViewRequest::Tip { root } => open_tip(owner, root),
        ViewRequest::Close { root } => close(owner, root),
    }
}

/// The screen's visible frame where `w` is (AppKit's space, y up).
fn visible(w: &NSWindow) -> NSRect {
    w.screen()
        .or_else(|| objc2_app_kit::NSScreen::mainScreen(w.mtm()))
        .map_or(
            NSRect::new(NSPoint::ZERO, NSSize::new(1600.0, 1000.0)),
            |s| s.visibleFrame(),
        )
}

/// A borderless, non-activating panel at the pop-up menu level, its view
/// rounded by `radius`, the system's shadow around it.
fn panel(mtm: MainThreadMarker, frame: NSRect, view: &RwgView, radius: f64) -> Retained<NSWindow> {
    let style = NSWindowStyleMask::Borderless
        | NSWindowStyleMask::NonactivatingPanel
        | NSWindowStyleMask::UtilityWindow;
    let p = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: the owner's entry keeps the panel; AppKit mustn't free it
    unsafe { p.setReleasedWhenClosed(false) };
    p.setFloatingPanel(true);
    p.setBecomesKeyOnlyIfNeeded(true);
    p.setLevel(objc2_app_kit::NSPopUpMenuWindowLevel);
    p.setOpaque(false);
    p.setBackgroundColor(Some(&NSColor::clearColor()));
    p.setHasShadow(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(true);
    }
    p.setContentView(Some(view));
    Retained::into_super(p)
}

fn anchor_parent(owner: &RwgView, anchor: NodeId) -> Option<Retained<NSWindow>> {
    let mut parent = owner.window();
    owner.with_state(|s, _| {
        if let Some(root) = s.doc.view_of(anchor)
            && let Some(entry) = s.views.iter().find(|e| e.root == root)
        {
            parent = Some(entry.window.clone());
        }
    });
    parent
}

/// Add the entry to the owner's views, draw it, show it over the owner.
#[cfg_attr(not(feature = "a11y"), allow(unused_mut))]
fn show(
    owner: &RwgView,
    mut entry: ViewEntry,
    parent: Option<&NSWindow>,
    order: impl FnOnce(&NSWindow),
) {
    let (root, window) = (entry.root, entry.window.clone());
    // VoiceOver's adapter, before the window shows
    #[cfg(feature = "a11y")]
    {
        entry.a11y = Some(crate::a11y::A11y::new(
            &entry.view,
            owner.page_window(),
            Some(root),
        ));
    }
    let mut added = false;
    owner.with_state(|s, _| {
        s.views.push(entry);
        s.render_view(root);
        added = true;
    });
    if !added {
        window.close();
        return;
    }
    if let Some(w) = parent.map(|w| w.retain()).or_else(|| owner.window()) {
        // the page's light / dark, not the system's (its title bar)
        objc2_app_kit::NSAppearanceCustomization::setAppearance(
            &*window,
            objc2_app_kit::NSAppearanceCustomization::appearance(&*w).as_deref(),
        );
        // SAFETY: both windows live; the child goes when it closes
        unsafe { w.addChildWindow_ordered(&window, NSWindowOrderingMode::Above) };
    }
    order(&window);
    window.invalidateShadow();
}

/// A `<dialog>` in a window of its own (ADR-0188): titled, a close button,
/// as big as its content within the screen, centred over the owner.
fn open_dialog(owner: &RwgView, root: NodeId, title: &str, modal: bool) {
    let Some(ow) = owner.window() else { return };
    let mtm = owner.mtm();
    let vis = visible(&ow);
    let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable;
    // the room the frame leaves for the content
    let bar = NSWindow::frameRectForContentRect_styleMask(
        NSRect::new(NSPoint::ZERO, NSSize::new(100.0, 100.0)),
        style,
        mtm,
    )
    .size
    .height
        - 100.0;
    let limits = Size::new(
        vis.size.width as f32,
        (vis.size.height - bar).max(1.0) as f32,
    );
    let mut size = None;
    owner.with_state(|s, _| {
        size = Some(
            s.doc
                .view_content_size(&mut **s.measure.borrow_mut(), root, limits),
        );
    });
    let Some(size) = size else { return };
    let (w, h) = (size.w.max(1.0) as f64, size.h.max(1.0) as f64);
    let of = ow.frame();
    let x = (of.origin.x + (of.size.width - w) / 2.0).clamp(
        vis.origin.x,
        (vis.origin.x + vis.size.width - w).max(vis.origin.x),
    );
    let y = (of.origin.y + (of.size.height - h - bar) / 2.0).clamp(
        vis.origin.y,
        (vis.origin.y + vis.size.height - h - bar).max(vis.origin.y),
    );
    let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let target = ViewTarget {
        owner: owner.page_window(),
        root,
        kind: ViewKind::Dialog { modal },
    };
    let view = RwgView::new_view(mtm, NSRect::new(NSPoint::ZERO, frame.size), target);
    // SAFETY: released only by its entry (`setReleasedWhenClosed(false)`)
    let window = unsafe {
        let w = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        w.setReleasedWhenClosed(false);
        w
    };
    window.setTitle(&NSString::from_str(title));
    window.setContentView(Some(&view));
    window.setDelegate(Some(view.as_delegate()));
    window.setAcceptsMouseMovedEvents(true);
    window.makeFirstResponder(Some(&view));
    owner.with_state(|s, _| s.doc.set_view_size(root, size));
    if modal {
        owner.block(1);
    }
    let entry = ViewEntry {
        root,
        kind: ViewKind::Dialog { modal },
        view,
        window,
        renderer: None,
        #[cfg(feature = "a11y")]
        a11y: None,
        monitor: None,
        initial_pointer: None,
    };
    show(owner, entry, None, |w| w.makeKeyAndOrderFront(None));
}

define_class!(
    // SAFETY: this NSWindow subclass only opts a borderless editor popup
    // into keyboard focus. It has no ivars or Drop implementation.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "RwgPopupWindow"]
    struct PopupWindow;

    impl PopupWindow {
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool { true }
    }
);

/// An editable HTML popup, sharing dialog view input and text services.
fn open_popup(owner: &RwgView, root: NodeId, anchor: NodeId, serial: u64) {
    let Some(window) = owner.window() else { return };
    let mtm = owner.mtm();
    let work = visible(&window);
    let mut frame = None;
    owner.with_state(|s, v| {
        if !s.doc.is_popup_instance(root, serial) {
            return;
        }
        let Some(at) = s.view_screen_rect(v, anchor) else {
            return;
        };
        let size = s.doc.view_content_size(
            &mut **s.measure.borrow_mut(),
            root,
            Size::new(work.size.width as f32, work.size.height as f32),
        );
        let rtl = s
            .doc
            .computed_style(anchor)
            .is_some_and(|style| style.direction.is_rtl());
        let placed = rwg_engine::popup_placement(
            Rect::new(
                at.origin.x as f32,
                -(at.origin.y + at.size.height) as f32,
                at.size.width as f32,
                at.size.height as f32,
            ),
            size,
            Rect::new(
                work.origin.x as f32,
                -(work.origin.y + work.size.height) as f32,
                work.size.width as f32,
                work.size.height as f32,
            ),
            rtl,
        );
        s.doc.set_view_size(root, placed.size());
        s.doc.pump(&mut **s.measure.borrow_mut());
        frame = Some(NSRect::new(
            NSPoint::new(
                placed.x.round() as f64,
                -(placed.y + placed.h).round() as f64,
            ),
            NSSize::new(placed.w as f64, placed.h as f64),
        ));
    });
    let Some(frame) = frame else {
        owner.with_state(|s, v| {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(v);
        });
        return;
    };
    let kind = ViewKind::Popup { serial };
    let view = RwgView::new_view(
        mtm,
        NSRect::new(NSPoint::ZERO, frame.size),
        ViewTarget {
            owner: owner.page_window(),
            root,
            kind,
        },
    );
    // SAFETY: standard NSWindow initialization on its main-thread subclass;
    // the entry retains it and disables release-on-close.
    let window: Retained<NSWindow> = unsafe {
        let popup: Retained<PopupWindow> = msg_send![PopupWindow::alloc(mtm),
            initWithContentRect: frame, styleMask: NSWindowStyleMask::Borderless,
            backing: NSBackingStoreType::Buffered, defer: false];
        popup.setReleasedWhenClosed(false);
        Retained::into_super(popup)
    };
    window.setContentView(Some(&view));
    window.setDelegate(Some(view.as_delegate()));
    window.setAcceptsMouseMovedEvents(true);
    window.setHasShadow(true);
    window.makeFirstResponder(Some(&view));
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    let mut radius = 0.0;
    owner.with_state(|s, _| {
        if let Some(style) = s.doc.computed_style(root) {
            radius = style
                .corner_radii(frame.size.width as f32, frame.size.height as f32)
                .tl as f64;
        }
    });
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(true);
    }
    let monitor = watch_outside(owner.page_window(), root, serial, &window);
    let entry = ViewEntry {
        root,
        kind,
        view,
        window,
        renderer: None,
        monitor,
        initial_pointer: None,
        #[cfg(feature = "a11y")]
        a11y: None,
    };
    let parent = anchor_parent(owner, anchor);
    show(owner, entry, parent.as_deref(), |w| {
        w.makeKeyAndOrderFront(None)
    });
    owner.with_state(|s, v| {
        s.doc.popup_opened(root, serial);
        let initial = keyboard_pointer(&s.doc, root);
        if let Some(entry) = s.views.iter_mut().find(|e| e.root == root) {
            entry.initial_pointer = initial;
        }
        s.pump_and_present(v);
    });
}

/// A `<select>`'s dropdown (ADR-0222): at least as wide as the `<select>`,
/// as tall as its rows within the room on its side, placed per the
/// window's `select_popup_placement` - below the box (above when there's
/// more room there), or with the selected row over it - inside the
/// screen's visible frame. A list that scrolls starts at the selected row.
fn open_picker(owner: &RwgView, root: NodeId, anchor: NodeId, serial: u64) {
    let Some(ow) = owner.window() else { return };
    let mtm = owner.mtm();
    let vis = visible(&ow);
    // the `<select>` on the screen (y up), and the list's natural size and
    // selected row
    let mut found = None;
    owner.with_state(|s, v| {
        if !s.doc.is_popup_instance(root, serial) {
            return;
        }
        let Some(at) = s.view_screen_rect(v, anchor) else {
            return;
        };
        let limits = Size::new(vis.size.width as f32, vis.size.height as f32);
        let size = s
            .doc
            .view_content_size(&mut **s.measure.borrow_mut(), root, limits);
        if !s.doc.is_popup_instance(root, serial) {
            return;
        }
        let selected = s
            .doc
            .dom()
            .descendants_iter(root)
            .find(|&r| s.doc.dom().has_state(r, rwg_dom::StateKind::Checked));
        let row = selected.and_then(|r| s.doc.box_of(r));
        found = Some((at, size, selected, row, s.placement));
    });
    let Some((at, size, selected, row, placement)) = found else {
        owner.with_state(|s, v| {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(v);
        });
        return;
    };
    let w = (size.w as f64).max(at.size.width).min(vis.size.width);
    // whole points up, so rounding never makes the list overflow (not
    // more: the window's bottom would show below the list's edge)
    let desired = (size.h as f64).ceil();
    let (vbottom, vtop) = (vis.origin.y, vis.origin.y + vis.size.height);
    let (abottom, atop) = (at.origin.y, at.origin.y + at.size.height);
    let (y, h, row_y) = match placement {
        rwg_engine::SelectPopupPlacement::Adjacent => {
            let below = (abottom - vbottom).max(0.0);
            let above = (vtop - atop).max(0.0);
            let up = desired > below && above > below;
            let h = desired.min((if up { above } else { below }).max(20.0));
            (if up { atop } else { abottom - h }, h, 0.0)
        }
        rwg_engine::SelectPopupPlacement::Centered => {
            // the selected row's middle on the box's middle, moved to stay
            // inside the visible frame
            let row = row.unwrap_or(Rect::new(0.0, 0.0, size.w, 20.0));
            let row_mid = (row.y + row.h / 2.0) as f64;
            let h = desired.min(vis.size.height);
            let ideal_top = (abottom + atop) / 2.0 + row_mid;
            let top = ideal_top.clamp(vbottom + h, vtop);
            // where the selected row stands in the list, scrolled
            (top - h, h, (top - ideal_top) as f32 + row.y)
        }
    };
    let x = at.origin.x.clamp(
        vis.origin.x,
        (vis.origin.x + vis.size.width - w).max(vis.origin.x),
    );
    // in whole points: AppKit would grow a window with a fractional
    // origin, and its bottom would show under the list's edge
    let frame = NSRect::new(NSPoint::new(x.round(), y.round()), NSSize::new(w, h));
    // laid out at its window's size; a list that scrolls brings the
    // selected row where it's meant to be
    let mut prepared = false;
    owner.with_state(|s, _| {
        s.doc.set_view_size(root, Size::new(w as f32, h as f32));
        s.doc.pump(&mut **s.measure.borrow_mut());
        if let Some(r) = selected.and_then(|r| s.doc.viewport_rect_of(r)) {
            s.doc.scroll_by(root, 0.0, r.y - row_y);
            s.doc.pump(&mut **s.measure.borrow_mut());
        }
        prepared = s.doc.is_popup_instance(root, serial);
    });
    if !prepared {
        owner.with_state(|s, v| {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(v);
        });
        return;
    }
    let target = ViewTarget {
        owner: owner.page_window(),
        root,
        kind: ViewKind::Picker { serial },
    };
    let view = RwgView::new_view(mtm, NSRect::new(NSPoint::ZERO, frame.size), target);
    let window = panel(mtm, frame, &view, PICKER_RADIUS);
    let monitor = watch_outside(owner.page_window(), root, serial, &window);
    let mut initial_pointer = None;
    owner.with_state(|s, _| initial_pointer = keyboard_pointer(&s.doc, root));
    let entry = ViewEntry {
        root,
        kind: ViewKind::Picker { serial },
        view,
        window,
        renderer: None,
        #[cfg(feature = "a11y")]
        a11y: None,
        monitor,
        initial_pointer,
    };
    let parent = anchor_parent(owner, anchor);
    show(owner, entry, parent.as_deref(), |w| w.orderFront(None));
    owner.with_state(|s, v| {
        s.doc.popup_opened(root, serial);
        s.pump_and_present(v);
    });
}

/// Close `owner`'s open dropdown on a press or a wheel anywhere but in
/// `panel` - any window of the app; the press goes no further.
fn watch_outside(
    owner: rwg_engine::Window,
    root: NodeId,
    serial: u64,
    panel: &NSWindow,
) -> Option<Retained<AnyObject>> {
    let panel_ptr = panel as *const NSWindow as usize;
    let mtm = panel.mtm();
    let block = RcBlock::new(move |e: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit hands the monitor a live event
        let event = unsafe { e.as_ref() };
        let window = event.window(mtm);
        let inside = window
            .as_ref()
            .is_some_and(|w| &**w as *const NSWindow as usize == panel_ptr);
        if inside {
            return e.as_ptr();
        }
        let mut closed = false;
        if let Some(v) = crate::platform::view_of(owner) {
            v.with_state(|s, v| {
                if s.doc.is_popup_instance(root, serial) {
                    let target = window.as_ref().and_then(|w| {
                        s.views
                            .iter()
                            .find(|e| std::ptr::eq(&*e.window, &**w))
                            .map(|e| e.root)
                    });
                    let mut ancestor = target;
                    while let Some(at) = ancestor {
                        if at == root {
                            return;
                        }
                        ancestor = s.doc.popup_parent(at);
                    }
                    s.doc.popup_outside(target);
                    s.pump_and_present(v);
                    closed = true;
                }
            });
        }
        if closed {
            std::ptr::null_mut()
        } else {
            e.as_ptr()
        }
    });
    let mask = NSEventMask::LeftMouseDown
        | NSEventMask::RightMouseDown
        | NSEventMask::OtherMouseDown
        | NSEventMask::ScrollWheel;
    // SAFETY: the block lives as long as the monitor, removed on close
    unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) }
}

/// A hover tip (ADR-0223): as big as `fit_tip` says, just below the
/// pointer (above it when there's no room below), inside the visible
/// frame; it never takes the mouse.
fn open_tip(owner: &RwgView, root: NodeId) {
    let Some(ow) = owner.window() else { return };
    let mtm = owner.mtm();
    let vis = visible(&ow);
    let mut size = None;
    owner.with_state(|s, _| {
        size = Some(s.doc.fit_tip(&mut **s.measure.borrow_mut(), root));
    });
    let Some(size) = size else { return };
    let (w, h) = (size.w as f64, size.h as f64);
    let at = NSEvent::mouseLocation();
    let x = at.x.clamp(
        vis.origin.x,
        (vis.origin.x + vis.size.width - w).max(vis.origin.x),
    );
    let below = at.y - CURSOR_GAP - h;
    let y = if below >= vis.origin.y {
        below
    } else {
        (at.y + 2.0).min(vis.origin.y + vis.size.height - h)
    };
    let frame = NSRect::new(NSPoint::new(x, y), NSSize::new(w, h));
    let target = ViewTarget {
        owner: owner.page_window(),
        root,
        kind: ViewKind::Tip,
    };
    let view = RwgView::new_view(mtm, NSRect::new(NSPoint::ZERO, frame.size), target);
    let window = panel(mtm, frame, &view, TIP_RADIUS);
    window.setIgnoresMouseEvents(true);
    let entry = ViewEntry {
        root,
        kind: ViewKind::Tip,
        view,
        window,
        renderer: None,
        #[cfg(feature = "a11y")]
        a11y: None,
        monitor: None,
        initial_pointer: None,
    };
    show(owner, entry, None, |w| w.orderFront(None));
}

impl ViewEntry {
    /// Close the window, its owner going (its views go with it).
    pub(crate) fn close(self) {
        if let Some(m) = &self.monitor {
            // SAFETY: the monitor this entry added
            unsafe { NSEvent::removeMonitor(m) };
        }
        self.window.setDelegate(None);
        self.window.orderOut(None);
        self.window.close();
        self.view.show(None);
        crate::view::keep_until_next_turn(self.view.clone(), Some(self.window.clone()));
    }
}

/// Close `root`'s window: off the owner's list, its watch removed, its
/// owner given back its input if it was modal.
fn close(owner: &RwgView, root: NodeId) {
    close_instance(owner, root, None);
}

fn close_instance(owner: &RwgView, root: NodeId, serial: Option<u64>) {
    let (mut entry, mut next) = (None, None);
    owner.with_state(|s, _| {
        if let Some(at) = s.views.iter().position(|e| {
            e.root == root && serial.is_none_or(|serial| matches!(e.kind, ViewKind::Popup { serial: n } | ViewKind::Picker { serial: n } if serial == n))
        }) {
            entry = Some(s.views.remove(at));
        }
        // the key goes back to the dialog under it, if any
        next = s
            .views
            .iter()
            .rev()
            .find(|e| matches!(e.kind, ViewKind::Dialog { .. } | ViewKind::Popup { .. })
                && s.doc.view_of(e.root) == Some(e.root))
            .map(|e| e.window.clone());
    });
    let Some(e) = entry else {
        if let Some(serial) = serial {
            owner.with_state(|s, _| s.doc.popup_closed(root, serial));
        }
        return;
    };
    if let Some(m) = &e.monitor {
        // SAFETY: the monitor this entry added
        unsafe { NSEvent::removeMonitor(m) };
    }
    if e.kind == (ViewKind::Dialog { modal: true }) {
        owner.block(-1);
    }
    if let Some(parent) = e.window.parentWindow() {
        parent.removeChildWindow(&e.window);
    }
    if let Some(w) = owner.window()
        && matches!(e.kind, ViewKind::Dialog { .. } | ViewKind::Popup { .. })
        && objc2_app_kit::NSApplication::sharedApplication(owner.mtm()).isActive()
        && e.window.isKeyWindow()
    {
        next.as_deref().unwrap_or(&w).makeKeyAndOrderFront(None);
    }
    e.window.setDelegate(None);
    e.window.orderOut(None);
    e.window.close();
    e.view.show(None);
    crate::view::keep_until_next_turn(e.view.clone(), Some(e.window.clone()));
    if let ViewKind::Popup { serial } | ViewKind::Picker { serial } = e.kind {
        owner.with_state(|s, v| {
            s.doc.popup_closed(root, serial);
            s.pump_and_present(v);
        });
    }
}
