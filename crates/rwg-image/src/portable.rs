//! Portable codecs: `image`, with direct `gif` animation APIs. Used off
//! Windows and macOS (no OS decoder rwg uses there), and on those two when
//! the `portable` feature forces it instead of WIC or ImageIO.

use rwg_gfx::DecodedImage;

use crate::DecodeError;

pub(crate) fn decode(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    let img = image::load_from_memory(bytes).map_err(|e| DecodeError(e.to_string()))?;
    let rgba = img.into_rgba8();
    let (width, height) = (rgba.width(), rgba.height());
    Ok(DecodedImage {
        width,
        height,
        rgba: rgba.into_raw(),
    })
}

/// The library owns GIF container parsing, metadata and pixel decoding.
/// Its low-level repeat API preserves absent versus infinite looping,
/// unlike `image` 0.25's GIF `loop_count` mapping (ADR-0282).
#[cfg(feature = "animated-gif")]
pub(crate) fn decode_gif(bytes: &[u8]) -> Result<crate::AnimatedImage, DecodeError> {
    use crate::animated::{GifFrame, canvas_bytes, composite_gif, error};

    let mut metadata = gif_decoder(bytes, true)?;
    let (width, height) = (
        usize::from(metadata.width()),
        usize::from(metadata.height()),
    );
    canvas_bytes(width, height, 1)?;
    let mut count = 0;
    while let Some(frame) = metadata.next_frame_info().map_err(error)? {
        if frame.width == 0 || frame.height == 0 {
            return Err(error("Invalid GIF frame dimensions"));
        }
        count += 1;
        canvas_bytes(width, height, count)?;
    }
    let plays = match metadata.repeat() {
        gif::Repeat::Finite(repeats) => Some(u32::from(repeats) + 1),
        gif::Repeat::Infinite => None,
    };
    drop(metadata);
    let mut decoder = gif_decoder(bytes, false)?;
    composite_gif(width, height, count, plays, |_| {
        let frame = decoder
            .next_frame_info()
            .map_err(error)?
            .ok_or_else(|| error("Missing GIF frame"))?;
        let (w, h) = (usize::from(frame.width), usize::from(frame.height));
        let (left, top, delay_ms, disposal) = (
            usize::from(frame.left),
            usize::from(frame.top),
            u64::from(frame.delay) * 10,
            frame.dispose as u8,
        );
        let mut rgba = vec![0; w * h * 4];
        decoder.read_into_buffer(&mut rgba).map_err(error)?;
        Ok(GifFrame {
            pixels: DecodedImage {
                width: w as u32,
                height: h as u32,
                rgba,
            },
            left,
            top,
            delay_ms,
            disposal,
        })
    })
}

#[cfg(feature = "animated-gif")]
fn gif_decoder(
    bytes: &[u8],
    metadata_only: bool,
) -> Result<gif::Decoder<std::io::Cursor<&[u8]>>, DecodeError> {
    use crate::animated::{MAX_BYTES, error};
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.check_frame_consistency(true);
    options.set_memory_limit(gif::MemoryLimit::Bytes(
        std::num::NonZeroU64::new(MAX_BYTES as u64).expect("nonzero animation budget"),
    ));
    // next_frame_info + OutputBuffer::None skips compressed payloads without
    // allocating/decoding pixel buffers. Validate the total budget first.
    options.skip_frame_decoding(metadata_only);
    options
        .read_info(std::io::Cursor::new(bytes))
        .map_err(error)
}

#[cfg(feature = "animated-webp")]
pub(crate) fn decode_webp(bytes: &[u8]) -> Result<crate::AnimatedImage, DecodeError> {
    use crate::animated::{AnimatedImage, AnimationFrame, canvas_bytes, error};
    use image::{AnimationDecoder, ImageDecoder, metadata::LoopCount};
    let mut decoder =
        image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(error)?;
    let (width, height) = decoder.dimensions();
    canvas_bytes(width as usize, height as usize, 1)?;
    let plays = match decoder.loop_count() {
        LoopCount::Infinite => None,
        LoopCount::Finite(count) => Some(count.get()),
    };
    if !decoder.has_animation() {
        let rgba = image::DynamicImage::from_decoder(decoder)
            .map_err(error)?
            .into_rgba8();
        return Ok(AnimatedImage::new(
            vec![AnimationFrame::new(
                DecodedImage {
                    width,
                    height,
                    rgba: rgba.into_raw(),
                },
                100,
            )],
            Some(1),
        ));
    }
    // The decoder's default background is None, which skips disposal clears.
    // Choose transparent black explicitly, as for the GIF compositor.
    decoder
        .set_background_color(image::Rgba([0; 4]))
        .map_err(error)?;
    let mut frames = Vec::new();
    for result in decoder.into_frames() {
        let frame = result.map_err(error)?;
        canvas_bytes(width as usize, height as usize, frames.len() + 1)?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay_ms = u64::from(numerator) / u64::from(denominator);
        let rgba = frame.into_buffer();
        if rgba.dimensions() != (width, height) {
            return Err(error("Portable WebP frame is not a full canvas"));
        }
        frames.push(AnimationFrame::new(
            DecodedImage {
                width,
                height,
                rgba: rgba.into_raw(),
            },
            delay_ms,
        ));
    }
    if frames.is_empty() {
        return Err(error("WebP has no frames"));
    }
    Ok(AnimatedImage::new(frames, plays))
}
