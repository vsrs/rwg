#![cfg(all(target_os = "linux", any(feature = "x11", feature = "wayland")))]
//! Linux desktop host with independently selectable X11 and Wayland backends.
mod backend;
mod desktop;
#[cfg(feature = "system-drag-drop")]
mod drag_image;
mod event_loop;
mod keyboard;
pub use backend::{BackendPreference, run, set_backend_preference};
pub use desktop::notify;
#[cfg(all(feature = "x11", feature = "a11y"))]
mod a11y;
mod chrome;
#[cfg(feature = "x11")]
mod clipboard;
#[cfg(feature = "x11")]
mod dialog_view;
#[cfg(feature = "x11")]
mod host;
#[cfg(feature = "x11")]
mod input;
mod keyboard_gen;
#[cfg(feature = "x11")]
mod menus;
#[cfg(feature = "x11")]
mod monitors;
#[cfg(feature = "x11")]
mod present;
#[cfg(feature = "x11")]
mod surface;
#[cfg(feature = "x11")]
mod tooltip;
#[cfg(feature = "wayland")]
mod wayland;
#[cfg(feature = "x11")]
mod wm;
pub use rwg_linux_text::Text;
#[cfg(feature = "x11")]
pub use surface::Surface;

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

#[cfg(all(feature = "x11", feature = "system-dialogs"))]
mod dialogs;

#[cfg(feature = "x11")]
mod ime;

#[cfg(feature = "x11")]
/// Top-down RGBA pixels read from a retained GLX surface.
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
#[cfg(feature = "x11")]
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

#[cfg(all(feature = "x11", feature = "system-drag-drop"))]
mod xdnd;

#[cfg(feature = "x11")]
mod popup;

#[cfg(feature = "x11")]
pub use host::set_icon;
