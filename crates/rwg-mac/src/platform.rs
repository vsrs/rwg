//! `rwg-mac` as the host's platform (ADR-0214, ADR-0241): it makes the
//! windows the engine's window table asks for and runs `NSApplication`'s
//! loop.
//!
//! - **Waking.** A finished resource load or a posted task wakes the loop
//!   through the main dispatch queue: a block that pumps every window. It
//!   runs in every run loop mode, so a window being resized keeps up.
//! - **Busy windows.** A window whose state a handler has borrowed is
//!   busy for [`Platform::with_document`] (`RwgView::try_document`).
//! - **One text measurer** for every window.
//! - **A minimal menu**: Quit, Close, Minimize - the key equivalents an app
//!   has on a Mac.
//! - **The clipboard** is the general pasteboard.

use rwg_value::names::ident;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::sel;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent,
    NSEventModifierFlags, NSEventType, NSMenu, NSMenuItem, NSScreen, NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use rwg_engine::window::{Platform, WindowPlacement, WindowSpec};
use rwg_engine::{Document, Window, WindowError};
use rwg_geom::Size;

use crate::view::RwgView;
use crate::window::{SharedMeasure, WindowState};
use crate::{Error, Result};

pub(crate) struct MacPlatform {
    mtm: MainThreadMarker,
    /// the host's windows and their views
    windows: RefCell<HashMap<Window, Retained<RwgView>>>,
    measure: SharedMeasure,
}

thread_local! {
    static PLATFORM: OnceCell<Rc<MacPlatform>> = const { OnceCell::new() };
}

/// The platform, made and installed the first time it's asked for.
fn platform(mtm: MainThreadMarker) -> Rc<MacPlatform> {
    if let Some(p) = PLATFORM.with(|p| p.get().cloned()) {
        return p;
    }
    let p = Rc::new(MacPlatform {
        mtm,
        windows: RefCell::new(HashMap::new()),
        measure: Rc::new(RefCell::new(rwg_text::default_engine_with_diagnostics(
            &rwg_engine::host::diagnostics(),
        ))),
    });
    PLATFORM.with(|cell| {
        let _ = cell.set(p.clone());
    });
    // a worker wakes the loop: every window pumps on the main thread
    rwg_engine::host::set_waker(|| {
        dispatch2::DispatchQueue::main().exec_async(wake);
    });
    // a changed appearance or Reduce Motion reaches every window
    crate::system::watch(mtm, settings_changed);
    // copy / cut / paste reach the general pasteboard (ADR-0081,
    // ADR-0244), for every document
    rwg_engine::host::set_clipboard(rwg_clipboard::system(None));
    rwg_engine::window::set_platform(p.clone());
    p
}

/// Every window pumps: a load finished or a task was posted.
pub(crate) fn wake() {
    #[cfg(feature = "system-dialogs")]
    if !crate::system_dialogs::modal() {
        rwg_engine::window::run_pending();
    }
    let views: Vec<Retained<RwgView>> = PLATFORM.with(|p| {
        p.get()
            .map(|p| p.windows.borrow().values().cloned().collect())
            .unwrap_or_default()
    });
    for v in views {
        v.with_state(|s, v| s.pump_and_present(v));
    }
}

/// The system's settings changed: every window's document follows.
fn settings_changed() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let now = crate::system::current(mtm);
    let views: Vec<Retained<RwgView>> = PLATFORM.with(|p| {
        p.get()
            .map(|p| p.windows.borrow().values().cloned().collect())
            .unwrap_or_default()
    });
    for v in views {
        v.with_state(|s, v| {
            let fixed = crate::system::fixed_dark(s.chrome);
            if crate::system::apply(&mut s.doc, now, fixed) {
                s.pump_and_present(v);
            }
        });
    }
}

/// The view showing `window`, if it's open.
pub(crate) fn view_of(window: Window) -> Option<Retained<RwgView>> {
    PLATFORM.with(|p| {
        p.get()
            .and_then(|p| p.windows.borrow().get(&window).cloned())
    })
}

/// `window`'s native window is gone: off the list.
pub(crate) fn forget(window: Window) {
    PLATFORM.with(|p| {
        if let Some(p) = p.get() {
            p.windows.borrow_mut().remove(&window);
        }
    });
}

impl Platform for MacPlatform {
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &self,
        owner: Window,
        kind: rwg_engine::system_dialogs::FileDialogKind,
        options: &rwg_engine::system_dialogs::FileDialogOptions,
    ) -> rwg_engine::system_dialogs::FileDialogResult {
        crate::system_dialogs::show(self.mtm, owner, kind, options)
    }
    #[cfg(feature = "system-dialogs")]
    fn file_dialog_async(
        &self,
        owner: Window,
        kind: rwg_engine::system_dialogs::FileDialogKind,
        options: rwg_engine::system_dialogs::FileDialogOptions,
        done: rwg_engine::system_dialogs::FileDialogCompletion,
    ) {
        crate::system_dialogs::sheet(self.mtm, owner, kind, &options, done);
    }
    #[cfg(feature = "system-dialogs")]
    fn cancel_file_dialog(&self, owner: Window) {
        crate::system_dialogs::cancel(owner);
    }

    fn prepare(&self, document: &mut Document) {
        prepare(document);
    }

    fn open(
        &self,
        window: Window,
        mut document: Document,
        spec: &WindowSpec,
    ) -> std::result::Result<(), String> {
        // a window opened before the platform: prepared now, after its load
        prepare(&mut document);
        let view = create(self, window, document, spec);
        self.windows.borrow_mut().insert(window, view);
        Ok(())
    }

    fn close(&self, window: Window) {
        match view_of(window) {
            Some(v) => v.destroy(),
            None => rwg_engine::window::window_destroyed(window),
        }
    }

    fn show(&self, window: Window, visible: bool) {
        if let Some(w) = view_of(window).and_then(|v| v.window()) {
            if visible {
                w.orderFront(None);
            } else {
                w.orderOut(None);
            }
        }
    }

    fn focus(&self, window: Window) {
        if let Some(w) = view_of(window).and_then(|v| v.window()) {
            w.makeKeyAndOrderFront(None);
        }
    }

    fn placement(&self, window: Window) -> Option<WindowPlacement> {
        let w = view_of(window)?.window()?;
        let frame = w.frame();
        let content = w.contentRectForFrameRect(frame);
        let top = main_screen_top(self.mtm);
        Some(WindowPlacement {
            position: (
                frame.origin.x as i32,
                (top - (frame.origin.y + frame.size.height)) as i32,
            ),
            size: Size::new(content.size.width as f32, content.size.height as f32),
            maximized: w.isZoomed(),
        })
    }

    fn with_document(
        &self,
        window: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> std::result::Result<(), WindowError> {
        let view = view_of(window).ok_or(WindowError::Closed)?;
        if view.is_closed() {
            return Err(WindowError::Closed);
        }
        view.try_document(f).ok_or(WindowError::Busy)?;
        // what `f` changed shows at the window's next pump
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(v) = view_of(window) {
                v.with_state(|s, v| s.pump_and_present(v));
            }
        });
        Ok(())
    }

    fn quit(&self) {
        let app = NSApplication::sharedApplication(self.mtm);
        app.stop(None);
        // `stop:` takes effect after the next event: one that does nothing
        if let Some(e) = NSEvent::otherEventWithType_location_modifierFlags_timestamp_windowNumber_context_subtype_data1_data2(
            NSEventType::ApplicationDefined,
            NSPoint::ZERO,
            NSEventModifierFlags::empty(),
            0.0,
            0,
            None,
            0,
            0,
            0,
        ) {
            app.postEvent_atStart(&e, true);
        }
    }
}

/// What a window's document is told of this platform before its page
/// loads.
fn prepare(doc: &mut Document) {
    // text comes from `NSTextInputClient`, not from key presses (ADR-0244)
    doc.set_host_text_input(true);
    #[cfg(feature = "vsync")]
    doc.use_frame_clock();
    // the editors read keys the Mac way (ADR-0243)
    doc.set_key_bindings(rwg_engine::KeyBindings::Mac);
    // dialogs, a `<select>`'s dropdown and tips show in windows of their
    // own (ADR-0254)
    doc.set_window_views(true);
    // the caret's blink, Reduce Motion, the appearance - as the host last
    // read them (ADR-0245)
    if let Some(mtm) = MainThreadMarker::new() {
        let fixed = crate::system::fixed_dark(doc.title_chrome_mode());
        crate::system::apply(doc, crate::system::current(mtm), fixed);
    }
}

/// The y of the main screen's top edge in AppKit's screen space (y up):
/// what a top-left position measures down from.
fn main_screen_top(mtm: MainThreadMarker) -> f64 {
    NSScreen::mainScreen(mtm).map_or(0.0, |s| s.frame().size.height)
}

/// Make the native window showing `window`'s document.
fn create(
    p: &MacPlatform,
    window: Window,
    mut doc: Document,
    spec: &WindowSpec,
) -> Retained<RwgView> {
    let mtm = p.mtm;
    let screen = NSScreen::mainScreen(mtm);
    let scale = screen
        .as_ref()
        .map_or(1.0, |s| s.backingScaleFactor() as f32);
    // the size the page asks for (ADR-0187), within the screen's visible
    // area; a size the page doesn't give is the spec's, in points
    let visible = screen.as_ref().map(|s| s.visibleFrame());
    let mut size = spec.size;
    if spec.size_to_content {
        let limits = visible.map_or(Size::new(1600.0, 1000.0), |v| {
            // less a title bar
            Size::new(v.size.width as f32, (v.size.height - 28.0).max(1.0) as f32)
        });
        let asked = doc.content_size(&mut **p.measure.borrow_mut(), limits);
        size = Size::new(
            asked.width.unwrap_or(size.w).min(limits.w),
            asked.height.unwrap_or(size.h).min(limits.h),
        );
    }
    let rect = NSRect::new(NSPoint::ZERO, NSSize::new(size.w as f64, size.h as f64));
    let mut style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // a window over another minimizes with it, not alone
    if spec.owner.is_some() {
        style.remove(NSWindowStyleMask::Miniaturizable);
    }
    // the page draws the title bar (ADR-0247): its content reaches the
    // window's top edge
    let chrome = doc.title_chrome_mode();
    let material = page_material(&doc, chrome);
    if chrome.is_some() {
        style |= NSWindowStyleMask::FullSizeContentView;
    }
    // SAFETY: released only by its owner (`setReleasedWhenClosed(false)`)
    let w = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the view holds the window; AppKit mustn't free it on close
    unsafe { w.setReleasedWhenClosed(false) };
    let title = doc.take_title_change().unwrap_or_default();
    w.setTitle(&NSString::from_str(&title));
    if let Some(mode) = chrome {
        // the system's title bar stays only as its buttons, `type=system`'s
        // (ADR-0247); `type=custom` draws its own
        w.setTitlebarAppearsTransparent(true);
        w.setTitleVisibility(objc2_app_kit::NSWindowTitleVisibility::Hidden);
        match mode {
            rwg_engine::TitleChromeMode::Custom => {
                for b in [
                    objc2_app_kit::NSWindowButton::CloseButton,
                    objc2_app_kit::NSWindowButton::MiniaturizeButton,
                    objc2_app_kit::NSWindowButton::ZoomButton,
                ] {
                    if let Some(b) = w.standardWindowButton(b) {
                        b.setHidden(true);
                    }
                }
            }
            rwg_engine::TitleChromeMode::System(_) => {
                // the page's title bar is at least as tall as the buttons',
                // and its content keeps clear of them (ADR-0253)
                let bar = w.frame().size.height - w.contentLayoutRect().size.height;
                doc.set_chrome_min_height(bar.max(0.0) as f32);
                doc.set_chrome_reserved(crate::view::traffic_lights_width(&w), 0.0);
            }
        }
    }
    doc.set_viewport(size);
    let mut state = WindowState::new(doc, window, scale, p.measure.clone());
    #[cfg(feature = "vsync")]
    {
        state.clock.pacing = spec.frame_pacing;
    }
    state.chrome = chrome;
    state.title_bar = (w.frame().size.height - w.contentLayoutRect().size.height).max(0.0) as f32;
    // a `type=system` strip shows the page's material, the title bar's
    // without one (ADR-0247)
    if matches!(chrome, Some(rwg_engine::TitleChromeMode::System(_))) {
        state.title_material =
            Some(material.unwrap_or(objc2_app_kit::NSVisualEffectMaterial::Titlebar));
    }
    state.placement = spec.select_popup_placement;
    let view = RwgView::new(mtm, rect, state);
    // VoiceOver's adapter, before the view shows (ADR-0248)
    #[cfg(feature = "a11y")]
    {
        let a = crate::a11y::A11y::new(&view, window, None);
        view.with_state(|s, _| s.a11y = Some(a));
    }
    // the page's view in a content view of its own, the system's materials
    // under it where the page shows them (ADR-0247, ADR-0271)
    let content = objc2_app_kit::NSView::initWithFrame(objc2_app_kit::NSView::alloc(mtm), rect);
    w.setContentView(Some(&content));
    view.setAutoresizingMask(
        objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
            | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    content.addSubview(&view);
    w.setDelegate(Some(view.as_delegate()));
    w.setAcceptsMouseMovedEvents(true);
    w.makeFirstResponder(Some(&view));
    // where: a saved position (top-left, screen px measured down), over
    // its owner, or centred
    let owner_view = spec.owner.and_then(view_of);
    let owner = owner_view.as_ref().and_then(|v| v.window());
    // a window over another stays above it (ADR-0246); a modal one takes
    // its input until it closes
    if let Some(o) = &owner {
        // SAFETY: both windows live; the child is removed when it closes
        unsafe { o.addChildWindow_ordered(&w, objc2_app_kit::NSWindowOrderingMode::Above) };
    }
    if spec.modal
        && let Some(o) = &owner_view
    {
        o.block(1);
        view.with_state(|s, _| s.modal_owner = spec.owner);
    }
    match (spec.position, owner) {
        (Some((x, y)), _) => {
            let top = main_screen_top(mtm);
            w.setFrameTopLeftPoint(NSPoint::new(x as f64, top - y as f64));
        }
        (None, Some(o)) => {
            let of = o.frame();
            let f = w.frame();
            w.setFrameOrigin(NSPoint::new(
                of.origin.x + (of.size.width - f.size.width) / 2.0,
                of.origin.y + (of.size.height - f.size.height) / 2.0,
            ));
        }
        (None, None) => w.center(),
    }
    if spec.maximized {
        w.zoom(None);
    }
    w.makeKeyAndOrderFront(None);
    let scale = view.backing_scale();
    view.with_state(|s, v| {
        s.set_scale(scale);
        s.pump_and_present_all(v);
    });
    view
}

/// The app's menu: Quit (Cmd+Q) under the app's name, a Window menu with
/// Close (Cmd+W) and Minimize (Cmd+M).
fn install_menu(mtm: MainThreadMarker, app: &NSApplication) {
    let item = |title: &str, action, key: &str| {
        // SAFETY: a standard action, sent along the responder chain
        unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(action),
                &NSString::from_str(key),
            )
        }
    };
    let bar = NSMenu::new(mtm);
    let name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "rwg".into());
    let app_menu = NSMenu::new(mtm);
    app_menu.addItem(&item(&format!("Quit {name}"), sel!(terminate:), ident::Q));
    let app_item = NSMenuItem::new(mtm);
    app_item.setSubmenu(Some(&app_menu));
    bar.addItem(&app_item);
    let window_menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str("Window"));
    window_menu.addItem(&item("Minimize", sel!(performMiniaturize:), "m"));
    window_menu.addItem(&item("Close", sel!(performClose:), "w"));
    let window_item = NSMenuItem::new(mtm);
    window_item.setSubmenu(Some(&window_menu));
    bar.addItem(&window_item);
    app.setMainMenu(Some(&bar));
    app.setWindowsMenu(Some(&window_menu));
}

/// One change counter and one timer for the entire application.
#[cfg(feature = "clipboard-watch")]
fn watch_clipboard() -> Retained<objc2_foundation::NSTimer> {
    use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};
    use rwg_clipboard::ClipboardVersion;
    use std::cell::Cell;
    use std::ptr::NonNull;

    let previous = Cell::new(ClipboardVersion::current());
    let tick = block2::RcBlock::new(move |_: NonNull<NSTimer>| {
        let now = ClipboardVersion::current();
        if previous.replace(now) != now {
            rwg_engine::window::clipboard_changed();
        }
    });
    // SAFETY: the timer retains the block, which captures only the counter
    // and runs on the main thread in common run loop modes.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(0.5, true, &tick);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

/// Run the loop until the close policy ends it (ADR-0214): the windows
/// opened so far show first. Returns at once when there's no window and
/// the policy wouldn't wait for one.
pub fn run() -> Result<()> {
    if !rwg_engine::window::start_loop() {
        return Ok(());
    }
    let mtm = MainThreadMarker::new().ok_or(Error::NotMainThread)?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    if app.mainMenu().is_none() {
        install_menu(mtm, &app);
    }
    platform(mtm);
    #[cfg(feature = "clipboard-watch")]
    let watch = watch_clipboard();
    rwg_engine::window::run_pending();
    // a program started from a terminal isn't brought forward on its own
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    app.run();
    #[cfg(feature = "clipboard-watch")]
    watch.invalidate();
    #[cfg(feature = "system-dialogs")]
    rwg_engine::window::run_pending();
    Ok(())
}

/// Open one window showing `html`, titled `title` (given to the page as
/// `document.title` would be, ADR-0216), and run the loop until the close
/// policy ends it (ADR-0214).
pub fn run_window(title: &str, html: &str) -> Result<()> {
    rwg_engine::Window::builder().title(title).html(html).open();
    run()
}

/// The page's `<title material="...">` on a Mac (ADR-0270): the first of
/// its names that is an AppKit material
/// ([`crate::materials::material_of`]), seen only behind
/// a `type=system` title strip; elsewhere a `host.material` warning says it
/// isn't shown.
fn page_material(
    doc: &rwg_engine::Document,
    chrome: Option<rwg_engine::TitleChromeMode>,
) -> Option<objc2_app_kit::NSVisualEffectMaterial> {
    let asked = doc.title_materials();
    if matches!(chrome, Some(rwg_engine::TitleChromeMode::System(_))) {
        return rwg_engine::choose_material(
            &asked,
            "macOS",
            crate::materials::material_of,
            &doc.diagnostics(),
        );
    }
    if !asked.is_empty() {
        doc.diagnostics().emit(rwg_engine::Diagnostic::new(
            rwg_engine::DiagnosticLevel::Warn,
            "host.material",
            "<title material>: macOS shows a material only behind <title type=\"system\">",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::{Diagnostic, DiagnosticSink, Document, ThemePreference, TitleChromeMode};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Recording(Mutex<Vec<Diagnostic>>);
    impl DiagnosticSink for Recording {
        fn emit(&self, d: &Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    #[test]
    fn the_mac_takes_its_own_materials_only_behind_a_system_title() {
        // ADR-0270
        use crate::materials::material_of;
        use objc2_app_kit::NSVisualEffectMaterial as M;
        assert_eq!(material_of("sidebar"), Some(M::Sidebar));
        assert_eq!(material_of("hud-window"), Some(M::HUDWindow));
        assert_eq!(material_of("mica-alt"), None, "Windows' name");
        assert_eq!(material_of("none"), None, "Windows' name");

        let sink = Arc::new(Recording::default());
        rwg_engine::host::set_diagnostics(sink.clone());
        let system = Some(TitleChromeMode::System(ThemePreference::Auto));
        let mut doc = Document::new();
        doc.load_html("<title type=system material=\"mica-alt sidebar\"><span>x</span></title>");
        assert_eq!(page_material(&doc, system), Some(M::Sidebar));
        assert!(sink.0.lock().unwrap().is_empty());

        doc.load_html("<title type=system material=mica><span>x</span></title>");
        assert_eq!(page_material(&doc, system), None, "the title bar's then");
        doc.load_html("<title material=sidebar>Plain</title>");
        assert_eq!(
            page_material(&doc, None),
            None,
            "not shown without type=system"
        );
        let warned = sink.0.lock().unwrap();
        assert_eq!(warned.len(), 2);
        assert!(warned.iter().all(|d| d.target == "host.material"));
    }
}
