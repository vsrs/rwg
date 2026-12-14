//! VoiceOver's adapter and KVO on the same view (ADR-0251, ADR-0252): the
//! adapter gives the view a runtime subclass, KVO another over it; the
//! adapter going must leave KVO's, so removing the observer doesn't throw
//! (upstream's adapter set the class back under it, and AppKit ended the
//! app). AppKit wants the main thread: no test harness, `main` runs there.

#[cfg(all(target_os = "macos", feature = "a11y"))]
fn main() {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::NSView;
    use objc2_foundation::{
        NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSRect,
        NSString,
    };
    use rwg_engine::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};

    struct NoTree;
    impl ActivationHandler for NoTree {
        fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
            None
        }
    }
    struct NoActions;
    impl ActionHandler for NoActions {
        fn do_action(&mut self, _: ActionRequest) {}
    }

    let mtm = MainThreadMarker::new().expect("the main thread");
    let view = NSView::initWithFrame(NSView::alloc(mtm), NSRect::ZERO);
    let class = |v: &NSView| v.class().name().to_str().unwrap_or("?").to_string();
    let plain = class(&view);

    // SAFETY: a live view, retained by the adapter
    let adapter = unsafe {
        rwg_accesskit_macos::SubclassingAdapter::new(
            &*view as *const NSView as *mut std::ffi::c_void,
            NoTree,
            NoActions,
        )
    };
    let subclassed = class(&view);
    assert_ne!(subclassed, plain, "the adapter's subclass");

    // KVO's subclass over the adapter's, as AppKit's Touch Bar support puts
    // on the first responder
    let observer = NSObject::new();
    let path = NSString::from_str("frame");
    // SAFETY: a live observer, removed below; no context
    unsafe {
        view.addObserver_forKeyPath_options_context(
            &observer,
            &path,
            NSKeyValueObservingOptions::New,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(class(&view), subclassed, "KVO's subclass on top");

    // the window closes: the adapter goes, KVO's class stays
    drop(adapter);
    // SAFETY: the observer added above; this threw before ADR-0252
    unsafe { view.removeObserver_forKeyPath(&observer, &path) };
    assert_eq!(
        class(&view),
        subclassed,
        "KVO gave back the adapter's class"
    );
    println!("a11y_kvo: ok ({plain} -> {subclassed}, KVO over it and gone)");
}

#[cfg(not(all(target_os = "macos", feature = "a11y")))]
fn main() {}
