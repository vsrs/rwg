//! Shared raster-animation frames and timeline (ADR-0278, ADR-0280).

use std::sync::Arc;

use rwg_gfx::{DecodedImage, ImageHandle};

use crate::DecodeError;

#[cfg(all(
    feature = "animated-gif",
    target_os = "macos",
    not(feature = "portable")
))]
#[path = "gif_container.rs"]
mod container;

pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_FRAMES: usize = 2048;

/// A full-canvas frame, with its encoded display duration in milliseconds.
#[derive(Debug)]
pub struct AnimationFrame {
    pub image: ImageHandle,
    pub delay_ms: u64,
}

/// Immutable frames shared by the resource cache; playback is per document.
#[derive(Debug)]
pub struct AnimatedImage {
    pub frames: Vec<AnimationFrame>,
    /// Total plays, including the first. `None` means indefinite repetition.
    pub plays: Option<u32>,
    ends: Vec<u64>,
}

impl AnimatedImage {
    pub fn decoded_bytes(&self) -> usize {
        self.frames
            .iter()
            .map(|frame| frame.image.0.rgba.len())
            .sum()
    }

    /// Frame index and next change, relative to playback's origin in ms.
    /// A completed finite animation holds its final frame without a timer.
    pub fn frame_at(&self, elapsed_ms: f64) -> (usize, Option<f64>) {
        if self.frames.len() == 1 {
            return (0, None);
        }
        let elapsed = if elapsed_ms.is_finite() {
            elapsed_ms.max(0.0)
        } else {
            0.0
        };
        let duration = *self.ends.last().expect("decoded frames") as f64;
        if self
            .plays
            .is_some_and(|plays| elapsed >= duration * plays as f64)
        {
            return (self.frames.len() - 1, None);
        }
        let position = elapsed % duration;
        let index = self.ends.partition_point(|&end| end as f64 <= position);
        let cycle_start = elapsed - position;
        let final_frame = index + 1 == self.frames.len()
            && self
                .plays
                .is_some_and(|plays| cycle_start / duration + 1.0 >= plays as f64);
        (
            index,
            (!final_frame).then_some(cycle_start + self.ends[index] as f64),
        )
    }
}

pub(crate) fn error(message: impl ToString) -> DecodeError {
    DecodeError(message.to_string())
}

/// Decode a compiled-in animated format, selected from its file signature.
/// `None` leaves other formats on the existing static-image path.
pub fn decode_animation(bytes: &[u8]) -> Option<Result<AnimatedImage, DecodeError>> {
    #[cfg(feature = "animated-gif")]
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(decode_gif(bytes));
    }
    #[cfg(feature = "animated-webp")]
    if crate::webp::is_webp(bytes) {
        return Some(crate::decode_webp(bytes));
    }
    None
}

impl AnimationFrame {
    pub(crate) fn new(pixels: DecodedImage, delay_ms: u64) -> Self {
        Self {
            image: ImageHandle(Arc::new(pixels)),
            delay_ms: if delay_ms == 0 { 100 } else { delay_ms },
        }
    }
}

/// Decode GIF disposal, transparent pixels, frame delays and loop counts.
/// Zero-delay frames use 100 ms; positive centisecond delays are preserved.
/// Total composited pixel storage plus working canvases is bounded to 64 MiB.
#[cfg(feature = "animated-gif")]
pub fn decode_gif(bytes: &[u8]) -> Result<AnimatedImage, DecodeError> {
    #[cfg(all(windows, not(feature = "portable")))]
    return crate::wic::decode_gif(bytes);
    #[cfg(all(target_os = "macos", not(feature = "portable")))]
    {
        let decoded = container::Container::parse(bytes)?;
        let mut packet = Vec::new();
        composite_gif(
            decoded.width,
            decoded.height,
            decoded.frames.len(),
            decoded.plays,
            |index| {
                let frame = &decoded.frames[index];
                decoded.packet(frame, &mut packet);
                Ok(GifFrame {
                    pixels: crate::decode(&packet)?,
                    left: frame.left,
                    top: frame.top,
                    delay_ms: frame.delay_ms,
                    disposal: frame.disposal,
                })
            },
        )
    }
    #[cfg(any(not(any(windows, target_os = "macos")), feature = "portable"))]
    crate::portable::decode_gif(bytes)
}

#[cfg(feature = "animated-gif")]
pub(crate) struct GifFrame {
    pub pixels: DecodedImage,
    pub left: usize,
    pub top: usize,
    pub delay_ms: u64,
    pub disposal: u8,
}

pub(crate) fn canvas_bytes(
    width: usize,
    height: usize,
    count: usize,
) -> Result<usize, DecodeError> {
    width
        .checked_mul(height)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n > 0 && count > 0 && count <= MAX_FRAMES && n <= MAX_BYTES / (count + 3))
        .ok_or_else(|| error("Animation exceeds decoded memory/frame limit"))
}

/// Both backends supply raw rectangles; composition has one implementation.
/// The callback must bound native pixel allocation to the canvas before decode.
#[cfg(feature = "animated-gif")]
pub(crate) fn composite_gif(
    width: usize,
    height: usize,
    count: usize,
    plays: Option<u32>,
    mut decode: impl FnMut(usize) -> Result<GifFrame, DecodeError>,
) -> Result<AnimatedImage, DecodeError> {
    let size = canvas_bytes(width, height, count)?;
    let mut canvas = vec![0; size];
    let mut previous = None;
    let mut disposal = 0;
    let mut rect = (0, 0, 0, 0);
    let mut frames = Vec::with_capacity(count);
    for index in 0..count {
        let frame = decode(index)?;
        match disposal {
            2 => {
                let (x, y, w, h) = rect;
                for row in y..y + h {
                    canvas[(row * width + x) * 4..(row * width + x + w) * 4].fill(0);
                }
            }
            3 => {
                if let Some(saved) = previous.take() {
                    canvas = saved;
                }
            }
            _ => {}
        }
        let (left, top, w, h) = (
            frame.left,
            frame.top,
            frame.pixels.width as usize,
            frame.pixels.height as usize,
        );
        if w == 0
            || h == 0
            || left > width
            || top > height
            || w > width - left
            || h > height - top
            || frame.pixels.rgba.len() != w * h * 4
            || frame.disposal > 3
        {
            return Err(error("Invalid GIF frame rectangle or disposal"));
        }
        previous = (frame.disposal == 3).then(|| canvas.clone());
        for row in 0..h {
            for col in 0..w {
                let source = (row * w + col) * 4;
                if frame.pixels.rgba[source + 3] != 0 {
                    let target = ((top + row) * width + left + col) * 4;
                    canvas[target..target + 4]
                        .copy_from_slice(&frame.pixels.rgba[source..source + 4]);
                }
            }
        }
        frames.push(AnimationFrame::new(
            DecodedImage {
                width: width as u32,
                height: height as u32,
                rgba: canvas.clone(),
            },
            frame.delay_ms,
        ));
        disposal = frame.disposal;
        rect = (left, top, w, h);
    }
    Ok(AnimatedImage::new(frames, plays))
}

impl AnimatedImage {
    pub(crate) fn new(frames: Vec<AnimationFrame>, plays: Option<u32>) -> Self {
        let mut total = 0;
        let ends = frames
            .iter()
            .map(|frame| {
                total += frame.delay_ms;
                total
            })
            .collect();
        Self {
            frames,
            plays,
            ends,
        }
    }
}

#[cfg(all(test, feature = "animated-gif"))]
mod tests {
    use super::*;
    use gif::{DisposalMethod, Repeat};
    use std::borrow::Cow;

    fn encoded(repeat: Option<Repeat>) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder =
                gif::Encoder::new(&mut bytes, 2, 1, &[255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
            if let Some(repeat) = repeat {
                encoder.set_repeat(repeat).unwrap();
            }
            for (left, pixels, delay, dispose) in [
                (0, vec![0, 0], 3, DisposalMethod::Keep),
                (0, vec![1], 5, DisposalMethod::Previous),
                (1, vec![2], 7, DisposalMethod::Background),
                (0, vec![1], 0, DisposalMethod::Keep),
            ] {
                encoder
                    .write_frame(&gif::Frame {
                        left,
                        width: pixels.len() as u16,
                        height: 1,
                        delay,
                        dispose,
                        buffer: Cow::Owned(pixels),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn composites_offsets_disposal_and_transparency() {
        let animation = decode_gif(&encoded(Some(Repeat::Infinite))).unwrap();
        let red = [255, 0, 0, 255];
        let green = [0, 255, 0, 255];
        let blue = [0, 0, 255, 255];
        for (frame, expected) in animation.frames.iter().zip([
            [red, red].concat(),
            [green, red].concat(),
            [red, blue].concat(),
            [green, [0; 4]].concat(),
        ]) {
            assert_eq!(frame.image.0.rgba, expected);
        }
        assert_eq!(animation.decoded_bytes(), 32);
        assert_eq!(animation.plays, None);
        assert_eq!(animation.frame_at(30.0), (1, Some(80.0)));
        assert_eq!(animation.frame_at(250.0), (0, Some(280.0)));
    }

    #[test]
    fn finite_repeats_hold_last_frame_and_zero_delay_does_not_spin() {
        let animation = decode_gif(&encoded(Some(Repeat::Finite(1)))).unwrap();
        assert_eq!(animation.plays, Some(2));
        assert_eq!(animation.frames[3].delay_ms, 100);
        assert_eq!(animation.frame_at(399.0), (2, Some(400.0)));
        assert_eq!(animation.frame_at(400.0), (3, None));
        assert_eq!(animation.frame_at(100_000.0), (3, None));
        assert_eq!(decode_gif(&encoded(None)).unwrap().plays, Some(1));
    }

    #[test]
    fn truncated_inputs_and_oversized_gifs_are_bounded() {
        assert!(decode_gif(b"GIF89a").is_err());
        assert!(decode_gif(b"GIF89a\xff\xff\xff\xff\x00\x00\x00\x3b").is_err());
        let bytes = encoded(None);
        for end in 0..bytes.len() {
            let result = decode_gif(&bytes[..end]);
            #[cfg(all(target_os = "macos", not(feature = "portable")))]
            assert!(result.is_err(), "accepted prefix {end}");
            // Library/native decoders may recover frames from truncation.
            // It must still return valid, bounded canvases, without panicking.
            if let Ok(image) = result {
                assert!(!image.frames.is_empty());
                assert!(image.frames.len() <= 4);
                assert!(
                    image
                        .frames
                        .iter()
                        .all(|frame| frame.image.0.rgba.len() == 8)
                );
            }
        }
        let mut huge = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut huge, 4096, 4096, &[255, 0, 0]).unwrap();
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    buffer: Cow::Borrowed(&[0]),
                    ..Default::default()
                })
                .unwrap();
        }
        assert!(decode_gif(&huge).is_err());
    }

    #[test]
    fn loop_extension_after_an_unrelated_application_is_found() {
        let mut bytes = encoded(Some(Repeat::Finite(2)));
        let palette_end = 13 + (3 << ((bytes[10] & 7) + 1));
        let mut unrelated = vec![0x21, 0xff, 11];
        unrelated.extend_from_slice(b"RWGTEST0001");
        unrelated.extend_from_slice(&[1, 0, 0]);
        bytes.splice(palette_end..palette_end, unrelated);
        assert_eq!(decode_gif(&bytes).unwrap().plays, Some(3));
    }

    #[test]
    fn frame_count_limit_is_checked_before_pixel_decode() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[255, 0, 0]).unwrap();
            let frame = gif::Frame {
                width: 1,
                height: 1,
                buffer: Cow::Borrowed(&[0]),
                ..Default::default()
            };
            for _ in 0..=MAX_FRAMES {
                encoder.write_frame(&frame).unwrap();
            }
        }
        assert!(decode_gif(&bytes).is_err());
        #[cfg(any(not(any(windows, target_os = "macos")), feature = "portable"))]
        {
            // Corrupt the first fixture's LZW data. Metadata scanning must
            // reject the frame count before attempting any pixel decode.
            let descriptor = bytes.iter().position(|&byte| byte == 0x2c).unwrap();
            bytes[descriptor + 12] = 0xff;
            let err = decode_gif(&bytes).unwrap_err().to_string();
            assert!(err.contains("memory/frame limit"), "{err}");
        }
    }

    #[test]
    fn decoders_preserve_local_palettes_and_interlace() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 4, 6, &[]).unwrap();
            encoder
                .write_frame(&gif::Frame {
                    left: 1,
                    top: 1,
                    width: 2,
                    height: 4,
                    interlaced: true,
                    palette: Some(vec![255, 0, 0, 0, 255, 0, 0, 0, 255]),
                    buffer: Cow::Borrowed(&[0, 1, 2, 0, 1, 2, 0, 1]),
                    ..Default::default()
                })
                .unwrap();
        }
        let animation = decode_gif(&bytes).unwrap();
        let pixels = &animation.frames[0].image.0.rgba;
        let colors = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
        for (index, color) in [0, 1, 1, 2, 2, 0, 0, 1].into_iter().enumerate() {
            let offset = ((index / 2 + 1) * 4 + index % 2 + 1) * 4;
            assert_eq!(&pixels[offset..offset + 4], &colors[color]);
        }
        assert_eq!(&pixels[..16], &[0; 16]);
    }

    #[test]
    fn transparent_pixels_keep_the_previous_frame_and_single_frames_sleep() {
        let mut bytes = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut bytes, 2, 1, &[255, 0, 0, 0, 255, 0]).unwrap();
            encoder
                .write_frame(&gif::Frame {
                    width: 2,
                    height: 1,
                    delay: 5,
                    buffer: Cow::Borrowed(&[0, 0]),
                    ..Default::default()
                })
                .unwrap();
            encoder
                .write_frame(&gif::Frame {
                    width: 2,
                    height: 1,
                    delay: 5,
                    transparent: Some(0),
                    buffer: Cow::Borrowed(&[1, 0]),
                    ..Default::default()
                })
                .unwrap();
        }
        let animation = decode_gif(&bytes).unwrap();
        assert_eq!(
            animation.frames[1].image.0.rgba,
            [0, 255, 0, 255, 255, 0, 0, 255]
        );
        let mut one = Vec::new();
        {
            let mut encoder = gif::Encoder::new(&mut one, 1, 1, &[255, 0, 0]).unwrap();
            encoder.set_repeat(Repeat::Infinite).unwrap();
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    delay: 5,
                    buffer: Cow::Borrowed(&[0]),
                    ..Default::default()
                })
                .unwrap();
        }
        assert_eq!(decode_gif(&one).unwrap().frame_at(9999.0), (0, None));
    }
}
