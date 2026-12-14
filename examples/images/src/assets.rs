//! `app://` asset bundle for the gallery - small, deliberately different
//! images (format, size, aspect ratio) embedded into the binary at compile
//! time, so the example has no filesystem dependency of its own (ADR-0041's
//! `AppAssets` is exactly this: "a host-provided bundle ... embedded bytes,
//! a packed archive, whatever the host wants").

use rwg::resources::{AppAssets, Response};

macro_rules! asset {
    ($path:literal, $content_type:literal) => {
        (
            $path,
            include_bytes!(concat!("../assets/", $path)) as &[u8],
            $content_type,
        )
    };
}

const ASSETS: &[(&str, &[u8], &str)] = &[
    asset!("red-tall.png", "image/png"),
    asset!("blue-wide.jpg", "image/jpeg"),
    asset!("stripes.gif", "image/gif"),
    asset!("animated.gif", "image/gif"),
    asset!("animated.webp", "image/webp"),
    asset!("logo.bmp", "image/bmp"),
];

pub struct GalleryAssets;

impl AppAssets for GalleryAssets {
    fn get(&self, path: &str) -> Option<Response> {
        ASSETS
            .iter()
            .find(|(p, _, _)| *p == path)
            .map(|(_, bytes, content_type)| {
                Response::new(bytes.to_vec(), Some(content_type.to_string()))
            })
    }
}
