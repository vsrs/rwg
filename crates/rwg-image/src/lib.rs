//! Raster image decode: resource bytes -> [`rwg_gfx::DecodedImage`] (straight
//! RGBA8), for `background-image: url(...)` (ADR-0041 follow-up) and
//! `<img>` (ADR-0043).
//!
//! Decode is a pure, backend-agnostic *transform* (unlike text shaping, which
//! fundamentally needs the OS font engine) - so it lives in its own small
//! crate rather than in `rwg-gfx` (which stays free of any codec dependency)
//! or `rwg-engine` (which owns *when* to decode and the per-URL cache, not
//! the decode itself). But "backend-agnostic" doesn't mean "one
//! implementation": on Windows the default is the `wic` module, a thin wrapper over
//! the OS's own decoder (WIC) - no extra codec dependencies, no `unsafe`-free
//! constraint to honor, and it's what's already there (ADR-0042); on macOS
//! it is the `imageio` module, the same over ImageIO (ADR-0258). The
//! portable path, the `portable` module (the `image` crate), is what any
//! other platform uses, and is also reachable on both via the `portable`
//! Cargo feature (`rwg`'s `portable-image`) - e.g. to sidestep COM, or to
//! decode byte for byte the same everywhere.
//!
//! The independent, default-off `animated-gif` feature adds `decode_gif`:
//! composited GIF frames, delays and repetition counts, using the same
//! pixel decoder as static images (or the portable decoder when selected).
//! No additional pixel codec is linked (ADR-0278). [`decode`] stays static.
//! Windows uses WIC frame enumeration and metadata directly (ADR-0279),
//! without compiling the fallback GIF container parser or repacking frames.
//! Portable GIF uses the `gif` library's frame and repeat APIs (ADR-0282).
//! The owned container fallback remains only on native macOS pending its
//! direct ImageIO port (docs/animated-images-macos.md).
//! `animated-webp` independently adds `decode_webp`: coalesced frames and
//! native timing metadata, via WIC / ImageIO or the portable decoder
//! (ADR-0280). Both formats share the resource cache and document timeline.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(all(target_os = "macos", not(feature = "portable")))]
mod imageio;
#[cfg(any(not(any(windows, target_os = "macos")), feature = "portable"))]
#[forbid(unsafe_code)]
mod portable;
#[cfg(all(windows, not(feature = "portable")))]
mod wic;

#[cfg(all(target_os = "macos", not(feature = "portable")))]
use imageio as imp;
#[cfg(any(not(any(windows, target_os = "macos")), feature = "portable"))]
use portable as imp;
#[cfg(all(windows, not(feature = "portable")))]
use wic as imp;

use rwg_gfx::DecodedImage;

#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
mod animated;
#[cfg(feature = "animated-gif")]
pub use animated::decode_gif;
#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
pub use animated::{AnimatedImage, AnimationFrame, decode_animation};
#[cfg(feature = "animated-webp")]
mod webp;
#[cfg(feature = "animated-webp")]
pub use webp::decode_webp;

/// Decode failed - the bytes weren't a supported image format, the format
/// support wasn't compiled in (see this crate's `Cargo.toml` feature list),
/// or (WIC, ImageIO) the OS decoder itself errored.
#[derive(Debug)]
pub struct DecodeError(String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "image decode failed: {}", self.0)
    }
}
impl std::error::Error for DecodeError {}

/// Decode `bytes` (a whole encoded image file - PNG, JPEG, GIF, WebP, BMP)
/// into straight RGBA8 pixels, via whichever backend this build compiled in
/// (see the module docs).
pub fn decode(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    imp::decode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode a 2x2 RGBA image with the `image` crate's own PNG encoder (a
    /// dev-dependency regardless of which backend is under test), so the
    /// test round-trips through a real codec rather than a hand-crafted byte
    /// literal.
    fn tiny_png() -> Vec<u8> {
        let pixels: Vec<u8> = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
        ];
        let img = image::RgbaImage::from_raw(2, 2, pixels).unwrap();
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn decodes_a_png_into_straight_rgba8() {
        let img = decode(&tiny_png()).unwrap();
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(
            img.rgba,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ]
        );
    }

    fn encode(img: image::DynamicImage, format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), format)
            .unwrap();
        bytes
    }

    #[test]
    fn a_translucent_pixel_comes_back_straight() {
        let img = image::RgbaImage::from_raw(1, 1, vec![200, 100, 50, 128]).unwrap();
        let png = encode(
            image::DynamicImage::ImageRgba8(img),
            image::ImageFormat::Png,
        );
        let px = decode(&png).unwrap().rgba;
        let want = [200u8, 100, 50, 128];
        // the OS decoders go through premultiplied alpha: within rounding
        for (got, want) in px.iter().zip(want) {
            assert!(got.abs_diff(want) <= 1, "{px:?} vs {want:?}");
        }
    }

    fn check_decoded_size(format: image::ImageFormat) {
        let rgb = image::RgbImage::from_fn(3, 2, |x, _| image::Rgb([x as u8 * 100, 0, 0]));
        let bytes = encode(image::DynamicImage::ImageRgb8(rgb), format);
        let img = decode(&bytes).unwrap_or_else(|e| panic!("{format:?}: {e}"));
        assert_eq!((img.width, img.height), (3, 2), "{format:?}");
        assert_eq!(img.rgba.len(), 3 * 2 * 4, "{format:?}");
        assert_eq!(img.rgba[3], 255, "{format:?}: opaque");
    }

    #[test]
    fn common_formats_decode_at_their_size() {
        use image::ImageFormat::*;
        for format in [Png, Jpeg, Gif, Bmp] {
            check_decoded_size(format);
        }
    }

    // The WIC WebP codec is optional on Windows.
    #[test]
    fn webp_decodes_at_its_size() {
        check_decoded_size(image::ImageFormat::WebP);
    }

    #[test]
    fn garbage_bytes_are_a_clean_error_not_a_panic() {
        let err = decode(b"not an image").unwrap_err();
        assert!(err.to_string().contains("image decode failed"));
    }
}
