#![cfg(all(target_os = "macos", feature = "system-drag-drop"))]
//! Real private pasteboards, headless document windows.
use objc2::Message;
use rwg_engine::drag_drop::{DataObject, Drag};
use rwg_engine::{CrudeText, DropOutcome, EventKind, Window};
use rwg_geom::{Point, Size};
use std::rc::Rc;

// AppKit initializes its pasteboard client on first use. Mirror the
// host's serial UI-thread access even with parallel Rust tests.
static PASTEBOARD: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn open() -> Window {
    let w = Window::builder()
        .html("<style>body{margin:0}div{height:80px}</style><div id=zone>note</div>")
        .open();
    w.with_document(|doc| {
        doc.set_viewport(Size::new(300., 200.));
        doc.pump(&mut CrudeText);
    })
    .unwrap();
    w
}

#[test]
fn typed_offer_reenters_and_rejects_a_different_pasteboard() {
    struct Note(Rc<str>);
    let _guard = PASTEBOARD.lock().unwrap();
    let window = open();
    window
        .with_document(|doc| {
            let zone = doc.query("#zone").unwrap();
            doc.on(zone, EventKind::DragOver, |_, e| e.prevent_default());
            doc.on(zone, EventKind::Drop, |_, e| {
                assert_eq!(&*e.drop_payload::<Note>().unwrap().0, "private");
                e.prevent_default();
            });
        })
        .unwrap();
    let mut drag = Drag::new()
        .local(Note(Rc::from("private")))
        .data_object_factory(|| {
            let object = DataObject::empty()?;
            object.set_bytes("org.rwg.note", &[0, 255])?;
            Ok(object)
        })
        .text("public");
    let (data, local) = drag.materialize().unwrap();
    assert!(
        data.formats()
            .unwrap()
            .iter()
            .any(|f| f.name().as_deref() == Some("org.rwg.note"))
    );
    let local = local.unwrap();
    let object = || DataObject::new(data.native().retain());
    let enter = || local.clone().enter(window, object()).unwrap();
    let at = Point::new(15., 15.);
    let mut first = enter();
    assert!(first.over(at, Default::default()));
    first.finish(DropOutcome::Aborted);
    assert!(!enter().drop_at(DataObject::empty().unwrap(), at, Default::default()));
    assert!(enter().drop_at(object(), at, Default::default()));
    window.close();
}

#[test]
fn script_offer_copies_bytes_and_finishes_after_cross_window_drop() {
    use rwg_engine::{MouseButton, drag_drop::DragResult};
    let _guard = PASTEBOARD.lock().unwrap();
    let from = open();
    let to = open();
    let at = Point::new(15., 15.);
    let mut request = from
        .with_document(|doc| {
            doc.eval_script(
                r#"
            globalThis.result = 'pending';
            const zone = document.getElementById('zone');
            zone.on('dragrequest', () => {
                const bytes = new Uint8Array([0,255]);
                window.performDrag({preview:'note', data:bytes, image:zone}).then(v=>result=v);
                bytes.fill(1);
            });
            zone.on('click', () => result='click');
        "#,
            )
            .unwrap();
            doc.pointer_down(at, MouseButton::Left, Default::default());
            doc.set_pointer_capture(doc.query("#zone").unwrap());
            let request = doc
                .drag_pointer_moved(
                    from,
                    Point::new(30., 15.),
                    Default::default(),
                    1,
                    Point::new(4., 4.),
                )
                .1
                .unwrap();
            assert!(doc.pointer_capture_element().is_none());
            doc.pointer_up(at, MouseButton::Left, Default::default());
            assert_eq!(doc.eval_script("result").unwrap(), r#""pending""#);
            request
        })
        .unwrap();
    to.with_document(|doc| {
        doc.eval_script(r#"
            const zone = document.getElementById('zone');
            zone.on('dragover', e => {
                if(e.dataTransfer.preview==='note' && e.dataTransfer.data===undefined) e.preventDefault();
            });
            zone.on('drop', e => {
                globalThis.bytes = [...new Uint8Array(e.dataTransfer.data)];
                e.preventDefault();
            });
        "#).unwrap();
    }).unwrap();
    let (data, local) = request.drag.materialize().unwrap();
    let offer = local
        .unwrap()
        .enter(to, DataObject::new(data.native().retain()))
        .unwrap();
    assert!(offer.drop_at(data, at, Default::default()));
    assert_eq!(
        to.with_document(|doc| doc.eval_script("bytes").unwrap())
            .unwrap(),
        "[0,255]"
    );
    request.drag.complete(DragResult::Copy);
    from.with_document(|doc| {
        doc.pump(&mut CrudeText);
        assert_eq!(doc.eval_script("result").unwrap(), r#""copy""#);
    })
    .unwrap();
    from.close();
    to.close();
}
