//! Native regression fixture for a worker completing during modal creation.

pub(super) fn run() {
    rwg::Window::builder()
        .title("Fast native dialogs")
        .size(560.0, 300.0)
        .expose("fast.complete", |call, _| {
            let remote = call
                .window()
                .and_then(|window| window.remote())
                .ok_or("Owner is gone")?;
            std::thread::spawn(move || {
                remote.post(|doc| {
                    if let Err(error) = doc.call("finishFast", &[]) {
                        eprintln!("FAST callback error: {error}");
                    }
                });
            });
            Ok(rwg::Value::Undefined)
        })
        .expose("fast.completed", |_, args| {
            println!("FAST completed {}", args[0]);
            Ok(rwg::Value::Undefined)
        })
        .expose("fast.close", |call, _| {
            if let Some(window) = call.window() {
                window.close();
            }
            Ok(rwg::Value::Undefined)
        })
        .html(include_str!("fast.html"))
        .on_ready(|_, _| println!("FAST ready"))
        .open();
    if let Err(error) = rwg::run() {
        eprintln!("FAST run error: {error}");
        std::process::exit(1);
    }
}
