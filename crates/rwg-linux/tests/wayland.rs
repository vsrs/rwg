#[cfg(not(target_os = "linux"))]
fn main() {}
#[cfg(target_os = "linux")]
fn main() -> Result<(), String> {
    linux::run()
}
#[cfg(target_os = "linux")]
mod linux {
    //! Real compositor callbacks, two EGL contexts and a wake from another thread.
    use rwg_engine::{FramePacing, Window};
    use std::{cell::Cell, rc::Rc, time::Duration};
    pub fn run() -> Result<(), String> {
        if std::env::var_os("RWG_LIVE_WAYLAND").is_none()
            && std::env::var("RWG_BACKEND").as_deref() != Ok("wayland")
        {
            eprintln!("Run with RWG_BACKEND=wayland to test native EGL");
            return Ok(());
        }
        rwg_engine::window::set_quit_when(rwg_engine::window::QuitWhen::LastWindowClosed);
        let frames = Rc::new(Cell::new(0));
        let count = frames.clone();
        let first = Window::builder()
            .size(360., 240.)
            .html("<div id=a>Compositor frame</div>")
            .on_ready(move |w, d| {
                let mut tick = 0;
                d.animate(move |doc, _| {
                    tick += 1;
                    let id = doc.query("#a").unwrap();
                    doc.set_attribute(
                        id,
                        "style",
                        if tick % 2 == 0 {
                            "background:red"
                        } else {
                            "background:blue"
                        },
                    );
                    tick < 6
                });
                d.on_frame_rendered(move |p| {
                    assert_eq!(p, FramePacing::Vsync);
                    count.set(count.get() + 1);
                    if count.get() == 5 {
                        w.close()
                    }
                });
            })
            .open();
        let (tx, rx) = std::sync::mpsc::channel();
        let second = Window::builder()
            .size(280., 180.)
            .html("<input value='Second window'>")
            .on_ready(move |w, d| {
                let mut ready = Some((w, d.remote()));
                d.on_frame_rendered(move |_| {
                    if let Some(pair) = ready.take() {
                        tx.send(pair).unwrap()
                    }
                });
            })
            .open();
        let worker = std::thread::spawn(move || {
            let (id, remote) = rx.recv_timeout(Duration::from_secs(8)).unwrap();
            std::thread::sleep(Duration::from_millis(450));
            assert!(remote.post(move |d| {
                assert!(d.viewport().w > 0.);
                id.close()
            }));
        });
        rwg_linux::run()?;
        worker.join().unwrap();
        assert!(frames.get() >= 5 && !first.is_open() && !second.is_open());
        eprintln!("Wayland frames {}", frames.get());
        Ok(())
    }
}
