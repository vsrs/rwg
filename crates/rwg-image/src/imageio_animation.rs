//! Coalesced WebP frames and timing from ImageIO (macOS 11+, ADR-0280).

use objc2_core_foundation::{CFData, CFDictionary, CFNumber, CFString, CFType, ConcreteType};
use objc2_core_graphics::CGImage;
use objc2_image_io::{
    CGImageSource, kCGImagePropertyPixelHeight, kCGImagePropertyPixelWidth,
    kCGImagePropertyWebPCanvasPixelHeight, kCGImagePropertyWebPCanvasPixelWidth,
    kCGImagePropertyWebPDelayTime, kCGImagePropertyWebPDictionary, kCGImagePropertyWebPLoopCount,
    kCGImagePropertyWebPUnclampedDelayTime,
};

use crate::DecodeError;
use crate::animated::{AnimatedImage, AnimationFrame, MAX_FRAMES, canvas_bytes, error};

fn property<'a, T: ConcreteType>(dict: &'a CFDictionary, key: &CFString) -> Option<&'a T> {
    // SAFETY: only ImageIO metadata dictionaries reach this function. Their
    // keys/values are CF objects; the dictionary owns the value for this
    // borrow's lifetime. downcast_ref checks the value's runtime type.
    let value = unsafe {
        dict.value((key as *const CFString).cast())
            .cast::<CFType>()
            .as_ref()?
    };
    value.downcast_ref()
}

pub(crate) fn decode_webp(bytes: &[u8]) -> Result<AnimatedImage, DecodeError> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: data and source are live CF objects. Property keys are ImageIO
    // exports available since macOS 11 (below rwg's deployment target 13).
    unsafe {
        let source =
            CGImageSource::with_data(&data, None).ok_or_else(|| error("ImageIO WebP source"))?;
        let count = source.count();
        if count == 0 || count > MAX_FRAMES {
            return Err(error("Invalid WebP frame count"));
        }
        let first = source
            .properties_at_index(0, None)
            .ok_or_else(|| error("ImageIO WebP properties"))?;
        let global = source.properties(None);
        let webp = global
            .as_deref()
            .and_then(|dict| property::<CFDictionary>(dict, kCGImagePropertyWebPDictionary))
            .or_else(|| property::<CFDictionary>(&first, kCGImagePropertyWebPDictionary));
        let integer = |key: &CFString| {
            webp.and_then(|dict| property::<CFNumber>(dict, key))
                .and_then(CFNumber::as_i64)
        };
        let width = integer(kCGImagePropertyWebPCanvasPixelWidth)
            .or_else(|| {
                property::<CFNumber>(&first, kCGImagePropertyPixelWidth).and_then(CFNumber::as_i64)
            })
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| error("ImageIO WebP canvas width"))?;
        let height = integer(kCGImagePropertyWebPCanvasPixelHeight)
            .or_else(|| {
                property::<CFNumber>(&first, kCGImagePropertyPixelHeight).and_then(CFNumber::as_i64)
            })
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| error("ImageIO WebP canvas height"))?;
        let size = canvas_bytes(width as usize, height as usize, count)?;
        let plays = u32::try_from(integer(kCGImagePropertyWebPLoopCount).unwrap_or(1))
            .map_err(|_| error("ImageIO WebP loop count"))?;
        let mut frames = Vec::with_capacity(count);
        for index in 0..count {
            let properties = source
                .properties_at_index(index, None)
                .ok_or_else(|| error("ImageIO WebP frame properties"))?;
            let webp = property::<CFDictionary>(&properties, kCGImagePropertyWebPDictionary);
            let seconds = webp
                .and_then(|dict| {
                    property::<CFNumber>(dict, kCGImagePropertyWebPUnclampedDelayTime)
                        .or_else(|| property::<CFNumber>(dict, kCGImagePropertyWebPDelayTime))
                })
                .and_then(CFNumber::as_f64)
                .or((count == 1).then_some(0.1))
                .ok_or_else(|| error("ImageIO WebP frame delay"))?;
            let delay_ms = (seconds * 1000.0).round();
            if !seconds.is_finite() || seconds < 0.0 || delay_ms > f64::from(0x00ff_ffff) {
                return Err(error("Invalid ImageIO WebP delay"));
            }
            let image = source
                .image_at_index(index, None)
                .ok_or_else(|| error("ImageIO WebP frame"))?;
            if CGImage::width(Some(&image)) != width as usize
                || CGImage::height(Some(&image)) != height as usize
            {
                return Err(error("ImageIO WebP frame is not a full canvas"));
            }
            let pixels = super::rgba_image(&image, Some(size))?;
            frames.push(AnimationFrame::new(pixels, delay_ms as u64));
        }
        Ok(AnimatedImage::new(frames, (plays != 0).then_some(plays)))
    }
}
