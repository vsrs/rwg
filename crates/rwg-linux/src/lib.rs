#![cfg(target_os = "linux")]
//! Linux desktop host. X11 is always available, Wayland is optional.
#[cfg(feature = "a11y")]
mod a11y;
mod chrome;
mod clipboard;
mod dialog_view;
mod host;
mod input;
mod keyboard_gen;
mod menus;
mod monitors;
mod present;
mod surface;
mod tooltip;
#[cfg(feature = "wayland")]
mod wayland;
mod wm;
pub use rwg_linux_text::Text;
pub use surface::Surface;

pub fn run() -> Result<(), String> {
    let backend = std::env::var("RWG_BACKEND").unwrap_or_else(|_| "auto".into());
    match backend.as_str() {
        "auto" | "x11" | "wayland" => {}
        _ => return Err(format!("unknown RWG_BACKEND {backend}")),
    }
    #[cfg(feature = "wayland")]
    if backend == "wayland"
        || backend == "auto"
            && (std::env::var_os("WAYLAND_DISPLAY").is_some()
                || std::env::var_os("WAYLAND_SOCKET").is_some())
    {
        // Fallback is safe only before handing any documents to the platform.
        match wayland::Session::connect() {
            Ok(session) => return session.run(),
            Err(e) if backend == "wayland" => return Err(e),
            Err(e) => eprintln!("Wayland unavailable ({e}), trying X11"),
        }
    }
    #[cfg(not(feature = "wayland"))]
    if backend == "wayland" {
        return Err("enable the wayland feature".into());
    }
    host::run()
}

pub fn run_window(title: &str, html: &str) -> Result<(), String> {
    rwg_engine::Window::builder().title(title).html(html).open();
    run()
}

fn scale_override() -> Option<f32> {
    std::env::var("RWG_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|s| (0.5..=4.).contains(s))
}

#[cfg(feature = "system-dialogs")]
mod dialogs;

mod ime;

/// Top-down RGBA pixels read from a retained GLX surface.
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
/// Render a pumped document on an unmapped drawable. Requires DISPLAY.
pub fn snapshot(
    doc: &rwg_engine::Document,
    size: rwg_geom::Size,
    scale: f32,
) -> Result<Snapshot, String> {
    let width = (size.w * scale).round() as i32;
    let height = (size.h * scale).round() as i32;
    if !(0.5..=4.).contains(&scale) || width <= 0 || height <= 0 || width > 16384 || height > 16384
    {
        return Err("invalid snapshot size".into());
    }
    Surface::open("rwg snapshot", width, height, scale)?.draw(|r| {
        r.set_fonts(Box::<rwg_linux_text::Text>::default());
        r.replay(doc.display_list(), None, doc.background())?;
        Ok(Snapshot {
            width: width as _,
            height: height as _,
            rgba: r.pixels()?,
        })
    })
}

#[cfg(feature = "system-drag-drop")]
mod xdnd;

mod popup;

#[cfg(feature = "desktop")]
mod desktop;
#[cfg(feature = "desktop")]
pub use desktop::notify;
pub use host::set_icon;
