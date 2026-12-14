//! The default macOS decoder: ImageIO - the OS's own image codecs, as WIC
//! is on Windows (ADR-0258). No codec code in the binary, and it reads
//! what the system reads (HEIC and AVIF besides the formats `image` has).
//!
//! ImageIO hands back a `CGImage` in whatever layout its codec chose; it is
//! drawn once into an RGBA8 bitmap in sRGB (an embedded colour profile
//! converted on the way), then un-premultiplied: a CoreGraphics bitmap
//! context only holds premultiplied alpha. An opaque pixel comes back
//! exactly; a translucent one within rounding of its premultiplied value.

use objc2_core_foundation::{CFData, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_image_io::CGImageSource;
use rwg_gfx::DecodedImage;

use crate::DecodeError;

#[cfg(feature = "animated-webp")]
#[path = "imageio_animation.rs"]
mod animation;
#[cfg(feature = "animated-webp")]
pub(crate) use animation::decode_webp;

pub(crate) fn decode(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    let err = |what: &str| DecodeError(format!("ImageIO: {what}"));
    let data = CFData::from_bytes(bytes);
    // SAFETY: `data` is a live CFData; no options
    let source = unsafe { CGImageSource::with_data(&data, None) }.ok_or_else(|| err("source"))?;
    // SAFETY: `source` is live; index 0 (an animation's first frame); no options
    let image =
        unsafe { source.image_at_index(0, None) }.ok_or_else(|| err("not an image it reads"))?;

    rgba_image(&image, None)
}

fn rgba_image(image: &CGImage, limit: Option<usize>) -> Result<DecodedImage, DecodeError> {
    let err = |what: &str| DecodeError(format!("ImageIO: {what}"));
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    let stride = w.checked_mul(4).ok_or_else(|| err("image too wide"))?;
    let len = stride
        .checked_mul(h)
        .ok_or_else(|| err("image too large"))?;
    let (width, height) = (
        u32::try_from(w).map_err(|_| err("image too wide"))?,
        u32::try_from(h).map_err(|_| err("image too tall"))?,
    );
    if limit.is_some_and(|limit| len > limit) {
        return Err(err("frame exceeds animation canvas limit"));
    }
    let mut rgba = vec![0u8; len];
    if len == 0 {
        return Ok(DecodedImage {
            width,
            height,
            rgba,
        });
    }

    // SAFETY: a constant CoreGraphics exports
    let space =
        CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).ok_or_else(|| err("sRGB"))?;
    // R, G, B, A in memory order
    let info = CGImageAlphaInfo::PremultipliedLast.0 | CGImageByteOrderInfo::OrderDefault.0;
    // SAFETY: `rgba` is `stride * h` bytes and outlives the context, which
    // is dropped at the end of this function
    let ctx = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            w,
            h,
            8,
            stride,
            Some(&space),
            info,
        )
    }
    .ok_or_else(|| err("bitmap"))?;
    let rect = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w as f64, h as f64));
    // over transparent black: the source's pixels, unblended
    CGContext::draw_image(Some(&ctx), rect, Some(image));
    drop(ctx);

    unpremultiply(&mut rgba);
    Ok(DecodedImage {
        width,
        height,
        rgba,
    })
}

/// Premultiplied RGBA8 -> straight, in place.
fn unpremultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a == 0 || a == 255 {
            continue;
        }
        for c in &mut px[..3] {
            *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiply_leaves_opaque_and_clear_pixels_and_scales_the_rest() {
        let mut px = [10, 20, 30, 255, 0, 0, 0, 0, 64, 32, 0, 128];
        unpremultiply(&mut px);
        assert_eq!(px, [10, 20, 30, 255, 0, 0, 0, 0, 128, 64, 0, 128]);
    }
}
