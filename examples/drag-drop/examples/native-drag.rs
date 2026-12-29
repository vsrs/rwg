//! Drag the card to the other window or a native editor. Optional absolute
//! paths on the command line also offer files to other applications.
#[cfg(all(
    feature = "system-drag-drop",
    any(windows, target_os = "macos", target_os = "linux")
))]
fn main() {
    use rwg::{DataObject, Drag, Window, events::EventKind};
    use std::{path::PathBuf, rc::Rc};

    struct Note(Rc<str>);
    let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    Window::builder()
        .title("Note source")
        .size(320., 160.)
        .position(80, 140)
        .html("<style>body{margin:20px} #card{padding:24px;background:#1565ac;color:white;border-radius:8px;cursor:grab}</style><div id=card>Drag this note</div>")
        .on_ready(move |window, doc| {
            let card = doc.query("#card").unwrap();
            doc.on(card, EventKind::DragRequest, move |_, _| {
                let paths = paths.clone();
                let drag = Drag::new()
                    .local(Note(Rc::from("Local note")))
                    .image(card)
                    .data_object_factory(move || {
                        let data = DataObject::empty()?;
                        data.set_text("Public note")?;
                        data.set_html("<b>Public note</b>")?;
                        if !paths.is_empty() {
                            data.set_files(&paths)?;
                        }
                        Ok(data)
                    })
                    .on_finish(|result| println!("NATIVE result {result:?}"));
                if let Err(error) = window.perform_drag(drag) {
                    eprintln!("{error}");
                }
            });
        }).open();
    Window::builder()
        .title("Note target")
        .size(320., 160.)
        .position(80, 390)
        .html("<style>body{margin:20px} #inbox{padding:24px;border:2px dashed #1565ac}</style><div id=inbox>Drop here</div>")
        .on_ready(|_, doc| {
            let inbox = doc.query("#inbox").unwrap();
            doc.on(inbox, EventKind::DragOver, |_, e| {
                if e.drop_payload::<Note>().is_some() {
                    e.prevent_default();
                }
            });
            doc.on(inbox, EventKind::Drop, move |ctx, e| {
                let text = e.drop_payload::<Note>().map(|note| note.0.clone());
                if let Some(text) = text {
                    println!("NATIVE received {text}");
                    ctx.post(move |doc| doc.set_text(inbox, &text));
                    e.prevent_default();
                }
            });
        }).open();
    rwg::run().unwrap();
}

#[cfg(not(all(
    feature = "system-drag-drop",
    any(windows, target_os = "macos", target_os = "linux")
)))]
fn main() {
    eprintln!("This example requires system-drag-drop on Windows, macOS, X11 or Wayland.");
}
