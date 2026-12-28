//! Exercise the real XDND exchange using events addressed to our test window.
//! Only run this on a test server because starting a drag grabs input.
use super::*;
use rwg_engine::{
    EventKind,
    drag_drop::{Drag, DragResult},
};

#[test]
#[ignore = "requires an isolated X11 server for the drag grabs"]
fn local_copy_and_escape() {
    if !matches!(
        std::env::var("RWG_CI_DISPLAY").as_deref(),
        Ok("isolated" | "managed")
    ) {
        return;
    }
    let host = Rc::new(Host::new().unwrap());
    ACTIVE.set(Rc::downgrade(&host));
    window::set_platform(host.clone());
    let results = Rc::new(RefCell::new(Vec::new()));
    let finished = results.clone();
    let count = Rc::new(Cell::new(0));
    let received = count.clone();
    let page = "<div id=card style='height:60px'>Source</div>
                <div id=zone style='height:60px'>Target</div>";
    let window = Window::builder()
        .size(320., 200.)
        .title("rwg XDND test")
        .html(page)
        .on_ready(move |win, doc| {
            let card = doc.query("#card").unwrap();
            let zone = doc.query("#zone").unwrap();
            doc.on(card, EventKind::DragRequest, move |_, _| {
                let results = finished.clone();
                let drag = Drag::new()
                    .local(123u32)
                    .image(card)
                    .on_finish(move |r| results.borrow_mut().push(r));
                win.perform_drag(drag).unwrap();
            });
            doc.on(zone, EventKind::DragOver, |_, e| e.prevent_default());
            doc.on(zone, EventKind::Drop, move |_, e| {
                if e.drop_payload::<u32>().is_some_and(|n| *n == 123) {
                    received.set(received.get() + 1);
                    e.prevent_default()
                }
            });
        })
        .open();
    window::run_pending();
    let c = &host.conn;
    let id = host.ids.borrow()[&window];
    let (a, b, scale) = {
        let view = host.view(window).unwrap();
        let mut v = view.borrow_mut();
        let View {
            doc, text, scale, ..
        } = &mut *v;
        doc.pump(text);
        let center = |selector| {
            doc.viewport_rect_of(doc.query(selector).unwrap())
                .unwrap()
                .center()
        };
        (center("#card"), center("#zone"), *scale)
    };
    for cancel in [false, true] {
        let (left, top) = c.origin(id);
        // SAFETY: initialize the tagged member of each event fully enough
        // for XSendEvent. Both display and window belong to the test host.
        unsafe {
            let mut press: x::XButtonEvent = std::mem::zeroed();
            press.type_ = x::ButtonPress;
            press.display = c.d;
            press.window = id;
            press.root = c.root();
            press.same_screen = 1;
            press.x = (a.x * scale) as i32;
            press.y = (a.y * scale) as i32;
            press.x_root = left + press.x;
            press.y_root = top + press.y;
            press.button = 1;
            (c.x.XSendEvent)(c.d, id, 0, 0, &mut press.into());
            let mut motion: x::XMotionEvent = std::mem::zeroed();
            motion.type_ = x::MotionNotify;
            motion.display = c.d;
            motion.window = id;
            motion.root = c.root();
            motion.same_screen = 1;
            motion.x = (b.x * scale) as i32;
            motion.y = (b.y * scale) as i32;
            motion.x_root = left + motion.x;
            motion.y_root = top + motion.y;
            motion.state = x::Button1Mask;
            (c.x.XSendEvent)(c.d, id, 0, 0, &mut motion.into());
            if cancel {
                let mut key: x::XKeyEvent = std::mem::zeroed();
                key.type_ = x::KeyPress;
                key.display = c.d;
                key.window = id;
                key.keycode = (c.x.XKeysymToKeycode)(c.d, 0xff1b).into();
                (c.x.XSendEvent)(c.d, id, 0, 0, &mut key.into());
            } else {
                press.type_ = x::ButtonRelease;
                press.state = x::Button1Mask;
                press.y = motion.y;
                press.y_root = motion.y_root;
                (c.x.XSendEvent)(c.d, id, 0, 0, &mut press.into());
            }
        }
        for _ in 0..10 {
            // SAFETY: round trip to collect replies before the next dispatch.
            unsafe {
                (c.x.XSync)(c.d, 0);
            }
            host.events().unwrap();
        }
        assert!(!host.source.borrow().is_active());
    }
    assert_eq!(count.get(), 1);
    assert_eq!(*results.borrow(), [DragResult::Copy, DragResult::Cancelled]);
    window.close();
    window::run_pending();
}
