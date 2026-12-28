//! `RwgView`: the `NSView` a window's page shows in, and its window's
//! delegate (ADR-0241).
//!
//! - **Flipped**, so its coordinates are the page's: DIP, top-left origin.
//! - **Layer-backed, drawn by rwg**: the picture is the layer's contents
//!   ([`RwgView::show`]); AppKit never draws it (`wantsUpdateLayer`).
//! - **The state** lives in an ivar, borrowed by one handler at a time
//!   ([`RwgView::with_state`]): a window whose state is borrowed is busy
//!   for [`rwg_engine::window::Platform::with_document`].
//! - **A view's window** (ADR-0254) has an `RwgView` too, with no state of
//!   its own: it shows a view of its owner's document, and its handlers
//!   run on the owner's state, the pointer in the view's coordinates.

#[cfg(feature = "system-drag-drop")]
use std::cell::Cell;
use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send,
};
use objc2_app_kit::{
    NSCursor, NSEvent, NSEventModifierFlags, NSTextInputClient, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSWindow, NSWindowDelegate,
};
#[cfg(feature = "system-drag-drop")]
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingDestination, NSDraggingInfo, NSDraggingSession,
    NSDraggingSource, NSPasteboardTypeFileURL, NSPasteboardTypeHTML, NSPasteboardTypePNG,
    NSPasteboardTypeRTF, NSPasteboardTypeRTFD, NSPasteboardTypeString, NSPasteboardTypeTIFF,
    NSPasteboardTypeURL,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound, NSNotification,
    NSObjectProtocol, NSPoint, NSRange, NSRect, NSSize, NSString, NSUInteger,
};
use rwg_engine::{CursorIcon, Modifiers, MouseButton};
use rwg_geom::{Point, Size};

use crate::views::{ViewKind, ViewTarget};
use crate::window::{Deferred, WindowState, as_contents};
use objc2_core_foundation::CFRetained;
use rwg_dom::NodeId;

// A provider can offer just one type, with no text or TIFF fallback.
#[cfg(feature = "system-drag-drop")]
fn drag_types() -> Retained<NSArray<NSString>> {
    use objc2_foundation::ns_string;
    // SAFETY: AppKit's exported pasteboard types are immutable constants.
    let types = unsafe {
        [
            crate::drag::marker(),
            NSPasteboardTypeFileURL,
            NSPasteboardTypeString,
            NSPasteboardTypeURL,
            NSPasteboardTypeHTML,
            NSPasteboardTypeRTF,
            NSPasteboardTypeRTFD,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
            ns_string!("public.utf16-plain-text"),
            ns_string!("public.utf16-external-plain-text"),
            ns_string!("public.jpeg"),
            ns_string!("com.compuserve.gif"),
            ns_string!("com.microsoft.bmp"),
            ns_string!("public.xml"),
            ns_string!("public.svg-image"),
            ns_string!("com.apple.xml-property-list"),
        ]
    };
    NSArray::from_slice(&types)
}

#[cfg(all(test, feature = "system-drag-drop"))]
#[test]
fn xml_offers_match_without_a_text_fallback() {
    let types = drag_types();
    for ty in [
        "public.xml",
        "public.svg-image",
        "com.apple.xml-property-list",
    ] {
        let offer = rwg_engine::drag_drop::DataObject::empty().unwrap();
        offer.set_bytes(ty, b"<root/>").unwrap();
        let matched = offer.native().availableTypeFromArray(&types);
        assert_eq!(matched.unwrap().to_string(), ty);
    }
}

pub(crate) struct ViewIvars {
    /// `None` once the window is gone, and for a view's window
    state: RefCell<Option<Box<WindowState>>>,
    /// a view's window: what it shows (ADR-0254)
    target: Option<ViewTarget>,
    /// the last frame shown
    last: RefCell<Option<CFRetained<CGImage>>>,
    /// a key down the input method has (marked text was open), while it
    /// interprets it: the page's if it hands it back (`doCommandBySelector:`)
    diverted: RefCell<Option<Diverted>>,
    #[cfg(feature = "system-drag-drop")]
    drop_session: RefCell<Option<rwg_engine::drag_drop::NativeDropSession>>,
    #[cfg(feature = "system-drag-drop")]
    drop_busy: Cell<bool>,
    #[cfg(feature = "system-drag-drop")]
    drop_left: Cell<bool>,
}

#[cfg(feature = "system-drag-drop")]
struct DropCall<'a>(&'a Cell<bool>);
#[cfg(feature = "system-drag-drop")]
impl Drop for DropCall<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// A key down as the page gets it: key, code, modifiers, repeat.
type Diverted = (
    rwg_engine::Key,
    rwg_engine::Code,
    rwg_engine::Modifiers,
    bool,
);

define_class!(
    // SAFETY: NSView has no subclassing requirements; `RwgView` does not
    // implement `Drop`
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "RwgView"]
    #[ivars = ViewIvars]
    pub(crate) struct RwgView;

    impl RwgView {
        #[cfg(feature = "vsync")]
        #[unsafe(method(rwgDisplayTick:))]
        fn display_tick(&self, link: &objc2_quartz_core::CADisplayLink) {
            self.with_state(|s, v| {
                if s.clock.current(link) {
                    s.frame_tick(v);
                }
            });
        }

        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        // a click on an inactive window reaches the page too
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        // AppKit asks for the layer's contents: the last frame
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let image = self.ivars().last.borrow().clone();
            self.show(image.as_deref());
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: NSView's own `setFrameSize:`, same signature
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            let size = Size::new(size.width as f32, size.height as f32);
            match self.root() {
                // a view's window: the view at its size
                Some(root) => self.with_state(|s, v| {
                    s.doc.set_view_size(root, size);
                    s.pump_and_present(v);
                    s.render_view(root);
                }),
                None => self.with_state(|s, v| {
                    s.resize(size);
                    s.pump_and_present_all(v);
                }),
            }
        }

        // another screen, another scale
        #[unsafe(method(viewDidChangeBackingProperties))]
        fn backing_changed(&self) {
            let scale = self.backing_scale();
            match self.root() {
                Some(root) => self.with_state(|s, _| s.render_view(root)),
                None => self.with_state(|s, v| {
                    s.set_scale(scale);
                    s.pump_and_present_all(v);
                }),
            }
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.on_mouse_down(event);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.on_mouse_up(event);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            self.on_mouse_moved(event);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            self.on_mouse_moved(event);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            let root = self.root();
            self.with_state(|s, v| {
                // not if the pointer is in another of the document's windows
                // already: its move came first
                if s.doc.pointer_view() != root {
                    return;
                }
                s.cursor = CursorIcon::Default;
                s.tips.clear(&mut s.doc);
                if s.doc.pointer_left() || s.doc.needs_pump() {
                    s.pump_and_present(v);
                }
            });
        }

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            self.on_wheel(event);
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            self.on_key_down(event);
        }

        #[unsafe(method(keyUp:))]
        fn key_up(&self, event: &NSEvent) {
            self.on_key_up(event);
        }

        // a modifier went down or up
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            self.on_flags_changed(event);
        }

        // the pointer came in: the page's cursor, not AppKit's
        #[unsafe(method(cursorUpdate:))]
        fn cursor_update(&self, _event: &NSEvent) {
            set_cursor(self.read(|s| s.cursor).unwrap_or_default());
        }
    }

    // SAFETY: `NSObjectProtocol` has no safety requirements
    unsafe impl NSObjectProtocol for RwgView {}

    // SAFETY: AppKit delivers these NSDraggingSource callbacks on the main thread.
    #[cfg(feature = "system-drag-drop")]
    unsafe impl NSDraggingSource for RwgView {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn drag_mask(&self, _: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            crate::drag::operation(context)
        }
        #[unsafe(method(draggingSession:willBeginAtPoint:))]
        fn drag_began(&self, session: &NSDraggingSession, _: NSPoint) {
            crate::drag::began(session);
        }
        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn drag_completed(&self, session: &NSDraggingSession, _: NSPoint, op: NSDragOperation) {
            let _turn = rwg_engine::window::platform_enter();
            crate::drag::ended(session, op);
        }
    }

    // SAFETY: signatures follow NSDraggingDestination on the UI thread.
    #[cfg(feature = "system-drag-drop")]
    unsafe impl NSDraggingDestination for RwgView {
        #[unsafe(method(draggingEntered:))]
        fn drag_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let Some(_busy) = self.begin_drop_call() else { return NSDragOperation::None };
            let _turn = rwg_engine::window::platform_enter();
            self.ivars().drop_left.set(false);
            let old = self.ivars().drop_session.borrow_mut().take(); drop(old);
            if !sender.draggingSourceOperationMask().contains(NSDragOperation::Copy) { return NSDragOperation::None; }
            let Some(window) = self.read(|s| s.window) else { return NSDragOperation::None };
            let Ok(mut session) = crate::drag::enter(window, sender) else { return NSDragOperation::None };
            let accepted = session.over(self.drag_point(sender), modifiers(NSEvent::modifierFlags_class()));
            let retained = self.store_drop_session(session);
            if accepted && retained { NSDragOperation::Copy } else { NSDragOperation::None }
        }
        #[unsafe(method(draggingUpdated:))]
        fn drag_updated(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let Some(_busy) = self.begin_drop_call() else { return NSDragOperation::None };
            let _turn = rwg_engine::window::platform_enter();
            let session = self.ivars().drop_session.borrow_mut().take();
            let Some(mut session) = session else { return NSDragOperation::None };
            let accepted = session.over(self.drag_point(sender), modifiers(NSEvent::modifierFlags_class()))
                && sender.draggingSourceOperationMask().contains(NSDragOperation::Copy);
            let retained = self.store_drop_session(session);
            if accepted && retained { NSDragOperation::Copy } else { NSDragOperation::None }
        }
        #[unsafe(method(draggingExited:))]
        fn drag_exited(&self, _: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            let _turn = rwg_engine::window::platform_enter();
            self.ivars().drop_left.set(true);
            let session = self.ivars().drop_session.borrow_mut().take(); drop(session);
        }
        #[unsafe(method(prepareForDragOperation:))]
        fn prepare_drop(&self, _: &ProtocolObject<dyn NSDraggingInfo>) -> bool { self.ivars().drop_session.borrow().is_some() }
        #[unsafe(method(performDragOperation:))]
        fn perform_drop(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let Some(_busy) = self.begin_drop_call() else { return false.into() };
            let _turn = rwg_engine::window::platform_enter();
            let session = self.ivars().drop_session.borrow_mut().take();
            let Some(session) = session else { return false.into() };
            if !crate::drag::valid(&session, sender) || !sender.draggingSourceOperationMask().contains(NSDragOperation::Copy) {
                session.finish(rwg_engine::DropOutcome::Dropped { accepted: false }); return false.into();
            }
            session.drop_at(rwg_clipboard::DataObject::new(sender.draggingPasteboard()), self.drag_point(sender), modifiers(NSEvent::modifierFlags_class()))
        }
        #[unsafe(method(draggingEnded:))]
        fn drag_ended(&self, _: &ProtocolObject<dyn NSDraggingInfo>) {
            let _turn = rwg_engine::window::platform_enter();
            self.ivars().drop_left.set(true);
            let session = self.ivars().drop_session.borrow_mut().take(); drop(session);
        }
        #[unsafe(method(wantsPeriodicDraggingUpdates))]
        fn periodic_drag_updates(&self) -> bool { true }
    }

    // Text and the input method's composition (ADR-0244). The page's
    // text isn't exposed: ranges are the marked text's alone.
    // SAFETY: the signatures are the protocol's
    unsafe impl NSTextInputClient for RwgView {
        #[unsafe(method(insertText:replacementRange:))]
        fn insert_text(&self, string: &AnyObject, _replacement: NSRange) {
            let text = ns_text(string);
            self.with_state(|s, v| {
                if s.ime.insert(&mut s.doc, &text) {
                    s.pump_and_present(v);
                }
            });
        }

        // a command (`moveLeft:`, `insertNewline:`): the key did it already
        #[unsafe(method(doCommandBySelector:))]
        // a command is the page's own key handling - but for a key the
        // input method had (marked text open): a dead key's layout
        // commits its accent and hands Tab, Enter, Esc, Backspace or an
        // arrow back this way; the page gets that key now
        fn do_command_by_selector(&self, _selector: Sel) {
            if self.marked_len() > 0 {
                return;
            }
            let Some((key, code, mods, repeat)) = self.ivars().diverted.borrow_mut().take() else {
                return;
            };
            self.with_state(|s, v| {
                if s.doc.key_down(key, code, mods, repeat) {
                    s.pump_and_present(v);
                }
            });
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        fn set_marked_text(&self, string: &AnyObject, selected: NSRange, _replacement: NSRange) {
            let text = ns_text(string);
            self.with_state(|s, v| {
                if s.ime.set_marked(&mut s.doc, &text, (selected.location, selected.length)) {
                    s.pump_and_present(v);
                }
            });
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            self.with_state(|s, v| {
                if s.ime.unmark(&mut s.doc) {
                    s.pump_and_present(v);
                }
            });
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            NSRange::new(self.marked_len(), 0)
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            match self.marked_len() {
                0 => NSRange::new(NSNotFound as NSUInteger, 0),
                n => NSRange::new(0, n),
            }
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            self.marked_len() > 0
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        fn attributed_substring(
            &self,
            _range: NSRange,
            _actual: *mut NSRange,
        ) -> Option<Retained<NSAttributedString>> {
            None
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn valid_attributes(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        // where the input method's windows go: under the caret, on screen
        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        fn first_rect(&self, _range: NSRange, _actual: *mut NSRange) -> NSRect {
            self.caret_on_screen()
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index(&self, _point: NSPoint) -> NSUInteger {
            NSNotFound as NSUInteger
        }
    }

    // SAFETY: the signatures are the protocol's
    unsafe impl NSWindowDelegate for RwgView {
        // the close button, Cmd+W: the hooks decide (ADR-0214)
        #[unsafe(method(windowShouldClose:))]
        fn window_should_close(&self, _sender: &NSWindow) -> bool {
            // a dialog in its own window: as Esc, `cancel` then close; the
            // engine closes the window
            if let Some(root) = self.root() {
                self.with_state(|s, v| {
                    if self.ivars().target.is_some_and(|t| matches!(t.kind, ViewKind::Popup { .. })) {
                        s.doc.close_popup(root);
                    } else {
                        s.doc.view_close_requested(root);
                    }
                    s.pump_and_present(v);
                });
            // not while a modal window is over it
            } else if !self.refuse_input() {
                self.with_state(|s, _| {
                    if rwg_engine::window::close_requested(s.window, &mut s.doc) {
                        s.deferred.push(Deferred::Destroy);
                    }
                });
            }
            // closed, if at all, by `Destroy`
            false
        }

        #[cfg(feature = "vsync")]
        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn occlusion_changed(&self, _n: &NSNotification) {
            if self.root().is_none() {
                self.with_state(|s,v| s.sync_animation_timer(v));
            }
        }

        #[cfg(feature = "vsync")]
        #[unsafe(method(windowDidChangeScreen:))]
        fn screen_changed(&self, _n: &NSNotification) {
            if self.root().is_none() {
                self.with_state(|s,v| {
                    s.clock.stop();
                    s.sync_animation_timer(v);
                });
            }
        }

        // the traffic lights hide in full screen, and come back
        #[unsafe(method(windowDidEnterFullScreen:))]
        fn did_enter_full_screen(&self, _n: &NSNotification) {
            self.sync_chrome_reserved();
        }

        #[unsafe(method(windowDidExitFullScreen:))]
        fn did_exit_full_screen(&self, _n: &NSNotification) {
            self.replace_traffic_lights();
            self.sync_chrome_reserved();
        }

        // AppKit lays the title bar out again: the traffic lights back
        // where a taller strip has them (ADR-0272)
        #[unsafe(method(windowDidResize:))]
        fn did_resize(&self, _n: &NSNotification) {
            self.replace_traffic_lights();
            self.dismiss_anchored_popup();
        }

        #[unsafe(method(windowDidMove:))]
        fn did_move(&self, _n: &NSNotification) {
            self.dismiss_anchored_popup();
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn did_become_key(&self, _n: &NSNotification) {
            self.set_active(true);
        }

        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _n: &NSNotification) {
            self.set_active(false);
            // AppKit resigns the previous window before completing the next
            // key transition. Observe its final key window on the next turn,
            // keeping parent popups alive while a child becomes key.
            // Closing a page can resign the key after destroy took its
            // state. AppKit still owns the delegate until close returns.
            let Some(page) = self.read(|s| s.window) else { return };
            let target = self.ivars().target;
            dispatch2::DispatchQueue::main().exec_async(move || {
                let Some(view) = crate::platform::view_of(page) else { return };
                let key = objc2_app_kit::NSApplication::sharedApplication(view.mtm()).keyWindow();
                view.with_state(|s, v| {
                    if let Some(target) = target
                        && let ViewKind::Popup { serial } = target.kind
                        && !s.doc.is_popup_instance(target.root, serial) { return; }
                    let root = key.as_ref().and_then(|w| s.views.iter()
                        .find(|e| std::ptr::eq(&*e.window, &**w)).map(|e| e.root));
                    s.doc.popup_outside(root);
                    s.pump_and_present(v);
                });
            });
            self.with_state(|s, v| s.dismiss_tip(v));
        }
    }
);

impl RwgView {
    #[cfg(feature = "system-drag-drop")]
    fn begin_drop_call(&self) -> Option<DropCall<'_>> {
        (!self.ivars().drop_busy.replace(true)).then(|| DropCall(&self.ivars().drop_busy))
    }
    #[cfg(feature = "system-drag-drop")]
    fn store_drop_session(&self, session: rwg_engine::drag_drop::NativeDropSession) -> bool {
        if self.read(|s| s.window.is_open()) != Some(true) {
            session.finish(rwg_engine::DropOutcome::WindowClosed);
            false
        } else if self.ivars().drop_left.get() {
            session.finish(rwg_engine::DropOutcome::Aborted);
            false
        } else {
            *self.ivars().drop_session.borrow_mut() = Some(session);
            true
        }
    }
    #[cfg(feature = "system-drag-drop")]
    fn drag_point(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> Point {
        let p = self.convertPoint_fromView(sender.draggingLocation(), None);
        Point::new(p.x as f32, p.y as f32)
    }
    fn dismiss_anchored_popup(&self) {
        if self
            .ivars()
            .target
            .is_some_and(|t| matches!(t.kind, ViewKind::Popup { .. } | ViewKind::Picker { .. }))
        {
            return;
        }
        self.with_state(|s, v| {
            if s.doc.popup().is_some() || s.doc.select_picker().is_some() {
                s.doc.close_popups();
                s.pump_and_present(v);
            }
        });
    }

    /// A view of `frame` showing `state`'s document.
    pub(crate) fn new(mtm: MainThreadMarker, frame: NSRect, state: WindowState) -> Retained<Self> {
        Self::make(
            mtm,
            frame,
            ViewIvars {
                state: RefCell::new(Some(Box::new(state))),
                target: None,
                last: RefCell::new(None),
                diverted: RefCell::new(None),
                #[cfg(feature = "system-drag-drop")]
                drop_session: RefCell::new(None),
                #[cfg(feature = "system-drag-drop")]
                drop_busy: Cell::new(false),
                #[cfg(feature = "system-drag-drop")]
                drop_left: Cell::new(false),
            },
        )
    }

    /// A view of `frame` for a view's window (ADR-0254).
    pub(crate) fn new_view(
        mtm: MainThreadMarker,
        frame: NSRect,
        target: ViewTarget,
    ) -> Retained<Self> {
        Self::make(
            mtm,
            frame,
            ViewIvars {
                state: RefCell::new(None),
                target: Some(target),
                last: RefCell::new(None),
                diverted: RefCell::new(None),
                #[cfg(feature = "system-drag-drop")]
                drop_session: RefCell::new(None),
                #[cfg(feature = "system-drag-drop")]
                drop_busy: Cell::new(false),
                #[cfg(feature = "system-drag-drop")]
                drop_left: Cell::new(false),
            },
        )
    }

    fn make(mtm: MainThreadMarker, frame: NSRect, ivars: ViewIvars) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSView's designated initializer
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        view.setWantsLayer(true);
        #[cfg(feature = "system-drag-drop")]
        if view.ivars().target.is_none() {
            // The default handler rejects non-files. Custom hooks can inspect
            // the original pasteboard for these common native offers.
            view.registerForDraggedTypes(&drag_types());
        }
        if let Some(layer) = view.layer() {
            // a frame is shown at its size, from the top-left, while a
            // resize waits for the next one
            // SAFETY: a constant QuartzCore exports
            layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityTopLeft });
        }
        // moves, and enter / leave, wherever the view is visible
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::CursorUpdate
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the view owns the area; no user info
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&view),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    /// The view as its window's delegate.
    pub(crate) fn as_delegate(&self) -> &ProtocolObject<dyn NSWindowDelegate> {
        ProtocolObject::from_ref(self)
    }

    /// Physical px per DIP where the view is now.
    pub(crate) fn backing_scale(&self) -> f32 {
        self.window()
            .map_or(1.0, |w| w.backingScaleFactor() as f32)
            .max(1.0)
    }

    /// Show `image` as the layer's contents, at the window's scale.
    pub(crate) fn show(&self, image: Option<&CGImage>) {
        let Some(layer) = self.layer() else {
            return;
        };
        layer.setContentsScale(self.backing_scale() as f64);
        // SAFETY: a `CGImage` is what `contents` takes
        unsafe { layer.setContents(image.map(as_contents)) };
        *self.ivars().last.borrow_mut() = image.map(objc2_core_foundation::Type::retain);
        if self.root().is_some() {
            return;
        }
        // the whole window, title bar included, as the compositor has it
        if let Some(root) = self
            .window()
            .and_then(|w| w.contentView())
            // SAFETY: the content view's superview, the window's frame view
            .and_then(|c| unsafe { c.superview() })
            .and_then(|f| f.layer())
        {
            let b = root.bounds().size;
            crate::snapshot::dump(&root, b.width, b.height, self.backing_scale() as f64);
        }
    }

    /// Run `f` on the window's state, the window counted on the stack
    /// (ADR-0214); then the AppKit calls it queued, then the engine's
    /// queue. Nothing when the state is borrowed already (a nested call
    /// from AppKit) or the window is gone.
    pub(crate) fn with_state(&self, f: impl FnOnce(&mut WindowState, &RwgView)) {
        #[cfg(feature = "system-dialogs")]
        if crate::system_dialogs::modal() {
            return;
        }
        // a view's window: its owner's state (ADR-0254)
        if let Some(t) = self.ivars().target {
            if let Some(owner) = crate::platform::view_of(t.owner) {
                owner.with_state(f);
            }
            return;
        }
        let guard = rwg_engine::window::platform_enter();
        let deferred = {
            let Ok(mut cell) = self.ivars().state.try_borrow_mut() else {
                return;
            };
            let Some(state) = cell.as_mut() else {
                return;
            };
            f(state, self);
            std::mem::take(&mut state.deferred)
        };
        self.run_deferred(deferred);
        // the engine's queue runs once nothing is on the stack
        drop(guard);
    }

    /// Make the AppKit calls a handler queued, its state released. Not
    /// generic: it may run handlers itself (`with_state`).
    fn run_deferred(&self, deferred: Vec<Deferred>) {
        for d in deferred {
            match d {
                Deferred::Title(t) => {
                    if let Some(w) = self.window() {
                        w.setTitle(&objc2_foundation::NSString::from_str(&t));
                    }
                }
                Deferred::Destroy => self.destroy(),
                Deferred::DarkFrame(dark) => {
                    // no window yet (the first frame comes as the view is
                    // sized, before it's put in one): asked again next frame
                    if self.window().is_none()
                        && let Ok(mut cell) = self.ivars().state.try_borrow_mut()
                        && let Some(s) = cell.as_mut()
                    {
                        s.frame_dark = None;
                    }
                    if let Some(w) = self.window() {
                        // SAFETY: constants AppKit exports
                        let name = unsafe {
                            if dark {
                                objc2_app_kit::NSAppearanceNameDarkAqua
                            } else {
                                objc2_app_kit::NSAppearanceNameAqua
                            }
                        };
                        let a = objc2_app_kit::NSAppearance::appearanceNamed(name);
                        objc2_app_kit::NSAppearanceCustomization::setAppearance(&*w, a.as_deref());
                        // its views' windows, a dialog's frame, look the same
                        if let Some(children) = w.childWindows() {
                            for c in children.iter() {
                                objc2_app_kit::NSAppearanceCustomization::setAppearance(
                                    &*c,
                                    a.as_deref(),
                                );
                            }
                        }
                    }
                }
                Deferred::Materials(masks, size, scale) => {
                    crate::materials::apply(self, &masks, size, scale)
                }
                Deferred::View(req) => crate::views::apply(self, req),
                #[cfg(feature = "a11y")]
                Deferred::A11yEvents(events) => events.raise(),
                #[cfg(feature = "a11y")]
                Deferred::A11yLater(wait) => {
                    let window = self
                        .ivars()
                        .state
                        .try_borrow()
                        .ok()
                        .and_then(|s| s.as_ref().map(|s| s.window));
                    if let Some(window) = window {
                        let when = dispatch2::DispatchTime::try_from(wait)
                            .unwrap_or(dispatch2::DispatchTime::NOW);
                        let _ = dispatch2::DispatchQueue::main().after(when, move || {
                            if let Some(v) = crate::platform::view_of(window) {
                                v.with_state(|s, _| {
                                    let scale = s.scale;
                                    let views = s.views.iter_mut().filter_map(|e| e.a11y.as_mut());
                                    for a in s.a11y.iter_mut().chain(views) {
                                        if let Some(e) = a.send_held(&s.doc, scale) {
                                            s.deferred.push(Deferred::A11yEvents(e));
                                        }
                                    }
                                });
                            }
                        });
                    }
                }
                Deferred::TrafficLights(strip) => {
                    if let Some(w) = self.window() {
                        place_traffic_lights(&w, strip);
                    }
                    // their room follows them
                    self.sync_chrome_reserved();
                }
                Deferred::Chrome(cmd) => {
                    if let Some(w) = self.window() {
                        match cmd {
                            rwg_engine::PendingChromeCommand::Minimize => w.miniaturize(None),
                            rwg_engine::PendingChromeCommand::ToggleMaximize => w.zoom(None),
                            // through `windowShouldClose:`: the hooks decide
                            rwg_engine::PendingChromeCommand::Close => w.performClose(None),
                        }
                    }
                }
                Deferred::WindowDrag(event) => {
                    if let Some(w) = self.window() {
                        w.performWindowDragWithEvent(&event);
                    }
                }
                Deferred::TitleDoubleClick => {
                    if let Some(w) = self.window() {
                        title_double_click(&w);
                    }
                }
                Deferred::Ime(ops) => {
                    // the context of the window typed in: the page's, or
                    // a dialog's that is key
                    if let Some(c) = self.typed_in().inputContext() {
                        if ops.discard {
                            c.discardMarkedText();
                        }
                        if ops.caret_moved {
                            c.invalidateCharacterCoordinates();
                        }
                        // a password field: Roman input sources only, as
                        // `NSSecureTextField` (ADR-0255)
                        if let Some(password) = ops.password {
                            let roman = objc2_foundation::NSArray::from_slice(&[
                                // SAFETY: a constant AppKit exports
                                unsafe { objc2_app_kit::NSAllRomanInputSourcesLocaleIdentifier },
                            ]);
                            c.setAllowedInputSourceLocales(password.then_some(&*roman));
                        }
                    }
                }
            }
        }
    }

    /// Run `f` on the document unless a handler of this window has it:
    /// [`rwg_engine::window::Platform::with_document`].
    pub(crate) fn try_document(
        &self,
        f: &mut dyn FnMut(&mut rwg_engine::Document),
    ) -> Option<bool> {
        let mut cell = self.ivars().state.try_borrow_mut().ok()?;
        let state = cell.as_mut()?;
        f(&mut state.doc);
        Some(true)
    }

    /// Whether the window's state is gone (it was destroyed).
    pub(crate) fn is_closed(&self) -> bool {
        self.ivars().state.try_borrow().is_ok_and(|s| s.is_none())
    }

    /// Close the window now: its state and document dropped, the engine
    /// told (ADR-0214).
    pub(crate) fn destroy(&self) {
        let Ok(mut cell) = self.ivars().state.try_borrow_mut() else {
            return;
        };
        let Some(mut state) = cell.take() else {
            return;
        };
        drop(cell);
        #[cfg(feature = "system-drag-drop")]
        {
            crate::drag::cancel(state.window);
            let session = self.ivars().drop_session.borrow_mut().take();
            if let Some(session) = session {
                session.finish(rwg_engine::DropOutcome::WindowClosed);
            }
        }
        state.stop_timers();
        state.doc.finish_unload(rwg_engine::UnloadReason::Code);
        let window = state.window;
        let owner = state.modal_owner;
        // its views' windows go with it
        let views = std::mem::take(&mut state.views);
        drop(state);
        for e in views {
            e.close();
        }
        // a modal window gives its owner its input back, and the focus
        if let Some(o) = owner.and_then(crate::platform::view_of) {
            o.block(-1);
            if let Some(w) = o.window() {
                w.makeKeyAndOrderFront(None);
            }
        }
        // The window and this view live on until AppKit is done with the
        // event in hand: a click on the page may close its own window, from
        // inside this view's `mouseUp:` (ADR-0251)
        let w = self.window();
        if let Some(w) = &w {
            w.setDelegate(None);
            w.close();
        }
        // the last frame goes now, whatever still holds the view
        self.show(None);
        keep_until_next_turn(self.retain(), w);
        crate::platform::forget(window);
        rwg_engine::window::window_destroyed(window);
    }

    /// The view the user types in: a dialog's window's when it is key,
    /// else this page's.
    fn typed_in(&self) -> Retained<RwgView> {
        let key = self.ivars().state.try_borrow().ok().and_then(|s| {
            s.as_ref()?
                .views
                .iter()
                .find(|e| e.window.isKeyWindow())
                .map(|e| e.view.clone())
        });
        key.unwrap_or_else(|| self.retain())
    }

    /// The view this view's window shows (ADR-0254); `None` for a page.
    pub(crate) fn root(&self) -> Option<NodeId> {
        self.ivars().target.map(|t| t.root)
    }

    /// The page's window this view's document belongs to.
    pub(crate) fn page_window(&self) -> rwg_engine::Window {
        match self.ivars().target {
            Some(t) => t.owner,
            None => self
                .ivars()
                .state
                .try_borrow()
                .ok()
                .and_then(|s| s.as_ref().map(|s| s.window))
                .expect("a page view has its state"),
        }
    }

    /// Read the window's state (the owner's, for a view's window); `None`
    /// while a handler has it.
    fn read<R>(&self, f: impl FnOnce(&WindowState) -> R) -> Option<R> {
        match self.ivars().target {
            Some(t) => crate::platform::view_of(t.owner)?.read(f),
            None => {
                let cell = self.ivars().state.try_borrow().ok()?;
                cell.as_deref().map(f)
            }
        }
    }

    /// Whether a modal window over this one takes its input now: then it
    /// comes to the front, with a beep, for a click (ADR-0246).
    fn refuse_input(&self) -> bool {
        let blocked = self.blocked();
        if blocked {
            objc2_app_kit::NSBeep();
            if let Some(child) = self
                .window()
                .and_then(|w| w.childWindows())
                .and_then(|c| c.lastObject())
            {
                child.makeKeyAndOrderFront(None);
            }
        }
        blocked
    }

    /// Whether a modal window over this one takes its input (no beep: a
    /// move, a key).
    fn blocked(&self) -> bool {
        // a view's own window never is
        self.root().is_none() && self.read(|s| s.blocked > 0).unwrap_or(false)
    }

    /// A modal window opened over this one (`+1`) or closed (`-1`).
    pub(crate) fn block(&self, by: i32) {
        if let Ok(mut cell) = self.ivars().state.try_borrow_mut()
            && let Some(s) = cell.as_mut()
        {
            s.blocked = s.blocked.saturating_add_signed(by);
        }
    }

    /// The marked text's length (UTF-16), 0 with none.
    fn marked_len(&self) -> usize {
        self.read(|s| s.ime.marked_len()).unwrap_or(0)
    }

    /// The focused field's caret in screen coordinates (AppKit's, y up);
    /// the view's top-left corner without one.
    fn caret_on_screen(&self) -> NSRect {
        let caret = self
            .read(|s| s.doc.text_input_state())
            .flatten()
            .and_then(|t| t.caret);
        let r = match caret {
            Some(c) => NSRect::new(
                NSPoint::new(c.x as f64, c.y as f64),
                NSSize::new(c.w.max(1.0) as f64, c.h as f64),
            ),
            None => NSRect::new(NSPoint::ZERO, NSSize::new(1.0, 1.0)),
        };
        let in_window = self.convertRect_toView(r, None);
        self.window()
            .map_or(in_window, |w| w.convertRectToScreen(in_window))
    }

    /// `keyDown:`: the page's `keydown`; then, for a field that takes text,
    /// the system's reading of the key - the text it types, an input
    /// method's composition - through `NSTextInputClient`. While an input
    /// method composes, the keys are its alone.
    fn on_key_down(&self, event: &NSEvent) {
        if self.refuse_input() {
            return;
        }
        let (key, code) = crate::keyboard::translate(event);
        let mods = modifiers(event.modifierFlags());
        let repeat = event.isARepeat();
        let mut interpret = false;
        let mut diverted = None;
        self.with_state(|s, v| {
            s.dismiss_tip(v);
            // composing: the input method's (ADR-0244)
            if s.ime.has_marked() {
                interpret = true;
                diverted = Some((key, code, mods, repeat));
                return;
            }
            let pump = s.doc.key_down(key, code, mods, repeat);
            interpret = !s.doc.last_key_default_prevented()
                && s.doc.text_input_state().is_some()
                && !mods.meta
                && !mods.ctrl;
            if pump {
                s.pump_and_present(v);
            }
        });
        if diverted.is_some() {
            *self.ivars().diverted.borrow_mut() = diverted;
        }
        if interpret {
            self.interpretKeyEvents(&NSArray::from_retained_slice(&[event.retain()]));
        }
        self.ivars().diverted.borrow_mut().take();
    }

    fn on_key_up(&self, event: &NSEvent) {
        let (key, code) = crate::keyboard::translate(event);
        let mods = modifiers(event.modifierFlags());
        self.with_state(|s, v| {
            if !s.ime.has_marked() && s.doc.key_up(key, code, mods) {
                s.pump_and_present(v);
            }
        });
    }

    /// A modifier key went down or up: its `keydown` / `keyup`.
    fn on_flags_changed(&self, event: &NSEvent) {
        let (key, code) = crate::keyboard::translate(event);
        let flags = event.modifierFlags();
        let Some(down) = crate::keyboard::modifier_state(code, flags) else {
            return;
        };
        let mods = modifiers(flags);
        self.with_state(|s, v| {
            let pump = if down {
                s.doc.key_down(key, code, mods, false)
            } else {
                s.doc.key_up(key, code, mods)
            };
            if pump {
                s.pump_and_present(v);
            }
        });
    }

    /// The traffic lights where the strip last had them, after AppKit put
    /// them back (ADR-0272).
    fn replace_traffic_lights(&self) {
        let mut strip = None;
        self.with_state(|s, _| strip = s.traffic_lights_at);
        if let (Some(strip), Some(w)) = (strip, self.window()) {
            place_traffic_lights(&w, strip);
        }
    }

    /// A `type=system` title strip keeps its content clear of the traffic
    /// lights (ADR-0253): their room, again.
    fn sync_chrome_reserved(&self) {
        let Some(w) = self.window() else { return };
        let left = traffic_lights_width(&w);
        self.with_state(|s, v| {
            if matches!(s.chrome, Some(rwg_engine::TitleChromeMode::System(_))) {
                s.doc.set_chrome_reserved(left, 0.0);
                s.pump_and_present_all(v);
            }
        });
    }

    fn set_active(&self, active: bool) {
        #[cfg(feature = "a11y")]
        let root = self.root();
        self.with_state(|s, v| {
            // a dialog's window taking the key from the page's: still key
            s.key = active;
            s.secure.set(active && s.ime.password());
            if s.doc.set_window_active(active) {
                s.pump_and_present(v);
            }
            // this window's adapter: the page's, or its view's (ADR-0254)
            #[cfg(feature = "a11y")]
            if let Some(a) = s.a11y_of(root)
                && let Some(e) = a.focus(active)
            {
                s.deferred.push(Deferred::A11yEvents(e));
            }
        });
    }

    /// The whole accessibility tree, for VoiceOver's first question
    /// (ADR-0248); `None` while a handler has the state.
    #[cfg(feature = "a11y")]
    pub(crate) fn initial_tree(
        &self,
        root: Option<NodeId>,
    ) -> Option<rwg_engine::accesskit::TreeUpdate> {
        let mut cell = self.ivars().state.try_borrow_mut().ok()?;
        let s = cell.as_mut()?;
        let scale = s.scale;
        let a = match root {
            None => s.a11y.as_mut()?,
            Some(r) => s.views.iter_mut().find(|e| e.root == r)?.a11y.as_mut()?,
        };
        Some(a.whole(&s.doc, scale))
    }

    /// Where `event` happened, in the page's DIP.
    fn at(&self, event: &NSEvent) -> Point {
        let p = self.convertPoint_fromView(event.locationInWindow(), None);
        Point::new(p.x as f32, p.y as f32)
    }

    fn on_mouse_down(&self, event: &NSEvent) {
        if self.refuse_input() {
            return;
        }
        let p = self.at(event);
        let mods = modifiers(event.modifierFlags());
        let clicks = event.clickCount();
        let event = event.retain();
        let root = self.root();
        self.with_state(|s, v| {
            // the pointer's events come from this window (ADR-0254)
            s.doc.set_pointer_view(root);
            s.dismiss_tip(v);
            s.mouse = p;
            // the page's title bar: a drag surface moves the window, a
            // double click there does what the system's title bar does
            if root.is_none()
                && s.chrome.is_some()
                && s.doc.hit_test_chrome(p) == rwg_engine::ChromeHit::Drag
            {
                s.deferred.push(if clicks == 2 {
                    Deferred::TitleDoubleClick
                } else {
                    Deferred::WindowDrag(event)
                });
                return;
            }
            // a scrollbar takes the click before the page
            if let Some(part) = s.doc.scrollbar_at(p) {
                let along = |p: Point| {
                    if part.axis == rwg_engine::SbAxis::Y {
                        p.y
                    } else {
                        p.x
                    }
                };
                if part.on_thumb {
                    s.sb_drag = Some((part, along(p) - part.thumb_start));
                    if s.doc.scrollbar_drag_start(part, p) {
                        s.pump_and_present(v);
                    }
                    sync_cursor(s);
                } else {
                    // the track: a page toward the click
                    let vp = s.doc.viewport();
                    let step = if part.axis == rwg_engine::SbAxis::Y {
                        vp.h
                    } else {
                        vp.w
                    } * 0.9;
                    let step = if along(p) < part.thumb_start {
                        -step
                    } else {
                        step
                    };
                    let (dx, dy) = if part.axis == rwg_engine::SbAxis::Y {
                        (0.0, step)
                    } else {
                        (step, 0.0)
                    };
                    s.doc.scroll_by(part.node, dx, dy);
                    s.pump_and_present(v);
                    s.doc.pointer_moved(p, mods, buttons());
                    s.pump_and_present(v);
                    s.cursor = s.doc.cursor();
                }
                return;
            }
            if s.doc.pointer_down(p, MouseButton::Left, mods) {
                s.pump_and_present(v);
            }
        });
    }

    fn on_mouse_up(&self, event: &NSEvent) {
        if self.blocked() {
            return;
        }
        let p = self.at(event);
        let mods = modifiers(event.modifierFlags());
        let root = self.root();
        self.with_state(|s, v| {
            s.doc.set_pointer_view(root);
            if s.sb_drag.take().is_some() {
                s.mouse = p;
                if s.doc.scrollbar_drag_end_at(p) {
                    s.pump_and_present(v);
                }
                sync_cursor(s);
                return;
            }
            if s.doc.pointer_up(p, MouseButton::Left, mods) {
                s.pump_and_present(v);
            }
        });
    }

    fn on_mouse_moved(&self, event: &NSEvent) {
        if self.blocked() {
            return;
        }
        let p = self.at(event);
        let mods = modifiers(event.modifierFlags());
        let root = self.root();
        #[cfg(feature = "system-drag-drop")]
        let mut pending = None;
        self.with_state(|s, v| {
            if let Some(entry) = s.views.iter_mut().find(|e| Some(e.root) == root)
                && let Some(initial) = entry.initial_pointer
            {
                let at = NSEvent::mouseLocation();
                if at.x == initial.x && at.y == initial.y {
                    return;
                }
                entry.initial_pointer = None;
            }
            s.doc.set_pointer_view(root);
            s.mouse = p;
            if let Some((part, grab)) = s.sb_drag {
                let along = if part.axis == rwg_engine::SbAxis::Y {
                    p.y
                } else {
                    p.x
                };
                s.doc.scrollbar_drag_to(part, along - grab);
                s.doc.pointer_moved(p, mods, buttons());
                s.pump_and_present(v);
                return;
            }
            let held = buttons();
            #[cfg(feature = "system-drag-drop")]
            let pump = if held & rwg_engine::events::buttons::LEFT != 0 && !crate::drag::busy() {
                // AppKit gives custom views no system threshold. Use four points
                // regardless of the backing scale, and allow a custom mousemove.
                let (pump, request) =
                    s.doc
                        .drag_pointer_moved(s.window, p, mods, held, Point::new(4., 4.));
                pending = request.map(|r| (s.window, r));
                pump
            } else {
                s.doc.pointer_moved(p, mods, held)
            };
            #[cfg(not(feature = "system-drag-drop"))]
            let pump = s.doc.pointer_moved(p, mods, held);
            if pump {
                s.pump_and_present(v);
            }
            sync_cursor(s);
            // tips come for the page's own windows, not a tip's
            if root.is_none()
                || matches!(
                    s.views
                        .iter()
                        .find(|e| Some(e.root) == root)
                        .map(|e| e.kind),
                    Some(ViewKind::Dialog { .. })
                )
            {
                s.sync_tip(v);
            }
        });
        // Factories and the session may re-enter this same view.
        #[cfg(feature = "system-drag-drop")]
        if let Some((window, request)) = pending {
            crate::drag::start(self, event, window, request);
        }
    }

    fn on_wheel(&self, event: &NSEvent) {
        if self.blocked() {
            return;
        }
        let p = self.at(event);
        let mods = modifiers(event.modifierFlags());
        let (dx, dy) = (
            event.scrollingDeltaX() as f32,
            event.scrollingDeltaY() as f32,
        );
        // a touchpad's deltas are px, applied as they come; a mouse wheel's
        // are lines, each a notch of 48 px as on Windows, smooth (ADR-0111).
        // Positive is toward the top / left, the content following the
        // fingers when scrolling is "natural" - the system has applied that
        let precise = event.hasPreciseScrollingDeltas();
        let root = self.root();
        self.with_state(|s, v| {
            s.doc.set_pointer_view(root);
            s.tips.wheel(v, &mut s.doc);
            s.mouse = p;
            let pump = if precise {
                s.doc.wheel(p, -dx, -dy, mods)
            } else {
                s.doc.wheel_notched(p, -dx * 48.0, -dy * 48.0, mods)
            };
            if pump || s.doc.needs_pump() {
                s.pump_and_present(v);
                // content moved under a pointer that didn't: `:hover` again
                if s.doc.pointer_moved(p, mods, buttons()) {
                    s.pump_and_present(v);
                }
                sync_cursor(s);
            }
        });
    }
}

/// A closed window and its view.
type Closed = (Retained<RwgView>, Option<Retained<NSWindow>>);

thread_local! {
    /// Closed windows and their views, kept to the main queue's next turn.
    static CLOSED: RefCell<Vec<Closed>> = const { RefCell::new(Vec::new()) };
}

/// Keep a closed window and its view alive until the main queue's next
/// turn: the event that closed it may still be running in them.
pub(crate) fn keep_until_next_turn(view: Retained<RwgView>, window: Option<Retained<NSWindow>>) {
    CLOSED.with(|c| c.borrow_mut().push((view, window)));
    dispatch2::DispatchQueue::main().exec_async(|| {
        let gone = CLOSED.with(|c| std::mem::take(&mut *c.borrow_mut()));
        drop(gone);
    });
}

/// What the traffic lights take at the left end of the title bar, in
/// points: to the zoom button's right edge, and as much again as the close
/// button keeps from the window's edge - the system title's own spacing.
/// None in full screen, where they hide.
pub(crate) fn traffic_lights_width(w: &NSWindow) -> f32 {
    if w.styleMask()
        .contains(objc2_app_kit::NSWindowStyleMask::FullScreen)
    {
        return 0.0;
    }
    let edge = |b: objc2_app_kit::NSWindowButton| {
        w.standardWindowButton(b).map(|b| {
            let r = b.convertRect_toView(b.bounds(), None);
            (r.origin.x, r.origin.x + r.size.width)
        })
    };
    match (
        edge(objc2_app_kit::NSWindowButton::CloseButton),
        edge(objc2_app_kit::NSWindowButton::ZoomButton),
    ) {
        (Some((left, _)), Some((_, right))) => (right + left.max(0.0)) as f32,
        _ => 0.0,
    }
}

/// The traffic lights centred in a title strip `strip` points tall, as far
/// from the window's left edge as from the strip's top (ADR-0272) - in a
/// taller strip than the system's, where AppKit would leave them at the
/// top. Electron's `trafficLightPosition` does the same: the title bar's
/// container view as tall as the strip, the buttons moved in it. AppKit
/// lays them out again on a resize and out of full screen: placed again
/// then. Nothing in full screen, where they hide.
pub(crate) fn place_traffic_lights(w: &NSWindow, strip: f32) {
    if w.styleMask()
        .contains(objc2_app_kit::NSWindowStyleMask::FullScreen)
    {
        return;
    }
    use objc2_app_kit::NSWindowButton as B;
    let buttons =
        [B::CloseButton, B::MiniaturizeButton, B::ZoomButton].map(|b| w.standardWindowButton(b));
    let [Some(close), Some(mini), Some(_)] = &buttons else {
        return;
    };
    // SAFETY: the buttons' superview's superview, the title bar's container
    let Some(container) = (unsafe { close.superview() }).and_then(|v| unsafe { v.superview() })
    else {
        return;
    };
    let strip = strip as f64;
    let button = close.frame().size.height;
    let margin = ((strip - button) / 2.0).max(0.0);
    let gap = mini.frame().origin.x - close.frame().origin.x;
    let mut bar = container.frame();
    bar.size.height = strip;
    bar.origin.y = w.frame().size.height - strip;
    container.setFrame(bar);
    for (i, b) in buttons.iter().flatten().enumerate() {
        b.setFrameOrigin(objc2_foundation::NSPoint::new(
            margin + gap * i as f64,
            margin,
        ));
    }
}

/// What a double click on a title bar does, as the user set it (Desktop &
/// Dock > "Double-click a window's title bar to"): zoom by default,
/// minimize, or nothing.
fn title_double_click(w: &NSWindow) {
    let key = NSString::from_str("AppleActionOnDoubleClick");
    let action = objc2_foundation::NSUserDefaults::standardUserDefaults()
        .stringForKey(&key)
        .map(|s| s.to_string());
    match action.as_deref() {
        Some("Minimize") => w.miniaturize(None),
        Some("None") => {}
        _ => w.zoom(None),
    }
}

/// The page's cursor where the pointer is now, shown if it changed.
fn sync_cursor(s: &mut WindowState) {
    let icon = s.doc.cursor();
    if icon != s.cursor {
        s.cursor = icon;
        set_cursor(icon);
    }
}

/// Show `icon`. AppKit has no public wait, help or diagonal-resize cursor:
/// those are the arrow.
fn set_cursor(icon: CursorIcon) {
    let cursor = match icon {
        CursorIcon::Pointer => NSCursor::pointingHandCursor(),
        CursorIcon::Text => NSCursor::IBeamCursor(),
        CursorIcon::Crosshair => NSCursor::crosshairCursor(),
        CursorIcon::Move => NSCursor::openHandCursor(),
        CursorIcon::NotAllowed => NSCursor::operationNotAllowedCursor(),
        #[allow(deprecated)]
        CursorIcon::EwResize => NSCursor::resizeLeftRightCursor(),
        #[allow(deprecated)]
        CursorIcon::NsResize => NSCursor::resizeUpDownCursor(),
        _ => NSCursor::arrowCursor(),
    };
    cursor.set();
}

/// The text of an `NSString` or `NSAttributedString` (`NSTextInputClient`
/// takes either).
fn ns_text(string: &AnyObject) -> String {
    if let Some(a) = string.downcast_ref::<NSAttributedString>() {
        a.string().to_string()
    } else if let Some(s) = string.downcast_ref::<NSString>() {
        s.to_string()
    } else {
        String::new()
    }
}

/// The keyboard modifiers of an event: Option is Alt, Command is Meta.
pub(crate) fn modifiers(flags: NSEventModifierFlags) -> Modifiers {
    Modifiers {
        shift: flags.contains(NSEventModifierFlags::Shift),
        ctrl: flags.contains(NSEventModifierFlags::Control),
        alt: flags.contains(NSEventModifierFlags::Option),
        meta: flags.contains(NSEventModifierFlags::Command),
        alt_graph: false,
    }
}

/// The mouse buttons held now, as `rwg_engine::events::buttons` bits.
fn buttons() -> u8 {
    let held = NSEvent::pressedMouseButtons();
    let mut b = 0;
    if held & 1 != 0 {
        b |= rwg_engine::events::buttons::LEFT;
    }
    if held & 2 != 0 {
        b |= rwg_engine::events::buttons::RIGHT;
    }
    if held & 4 != 0 {
        b |= rwg_engine::events::buttons::MIDDLE;
    }
    b
}
