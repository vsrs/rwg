//! Animated WebP through the selected pixel backend (ADR-0280).

use crate::{AnimatedImage, DecodeError};

pub(crate) fn is_webp(bytes: &[u8]) -> bool {
    bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

/// Decode coalesced WebP frames, millisecond delays and total play count.
/// Native decoders own container parsing and frame composition. Zero delays
/// use 100 ms; other delays are preserved. Pixel/frame budgets match GIF.
pub fn decode_webp(bytes: &[u8]) -> Result<AnimatedImage, DecodeError> {
    if !is_webp(bytes) {
        return Err(crate::animated::error("Expected a WebP container"));
    }
    #[cfg(all(windows, not(feature = "portable")))]
    return crate::wic::decode_webp(bytes);
    #[cfg(all(target_os = "macos", not(feature = "portable")))]
    return crate::imageio::decode_webp(bytes);
    #[cfg(any(not(any(windows, target_os = "macos")), feature = "portable"))]
    crate::portable::decode_webp(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &[u8] = include_bytes!("../tests/fixtures/two.webp");

    #[test]
    fn timings_repetition_and_static_images() {
        for bytes in [TWO, include_bytes!("../tests/fixtures/lossy.webp")] {
            let animation = decode_webp(bytes).unwrap();
            assert_eq!(animation.frames.len(), 2);
            assert_eq!(animation.plays, None);
            assert_eq!(
                animation
                    .frames
                    .iter()
                    .map(|f| f.delay_ms)
                    .collect::<Vec<_>>(),
                [80, 120]
            );
            assert_eq!(animation.frame_at(79.0), (0, Some(80.0)));
            assert_eq!(animation.frame_at(80.0), (1, Some(200.0)));
            assert_eq!(animation.frame_at(400.0), (0, Some(480.0)));
            assert_eq!(animation.decoded_bytes(), 128);
            let pixel = &animation.frames[1].image.0.rgba[..4];
            assert_eq!(pixel[3], 128);
            for (&actual, expected) in pixel[..3].iter().zip([0u8, 0, 255]) {
                assert!(
                    actual.abs_diff(expected) <= 3,
                    "unexpected source pixel {pixel:?}"
                );
            }
        }
        let still = decode_webp(include_bytes!("../tests/fixtures/still.webp")).unwrap();
        assert_eq!(still.frames.len(), 1);
        assert_eq!(still.frame_at(10_000.0), (0, None));
        let mut finite = TWO.to_vec();
        let anim = finite.windows(4).position(|w| w == b"ANIM").unwrap();
        finite[anim + 12..anim + 14].copy_from_slice(&1u16.to_le_bytes());
        let finite = decode_webp(&finite).unwrap();
        assert_eq!(finite.plays, Some(1));
        assert_eq!(finite.frame_at(80.0), (1, None));
        assert_eq!(finite.frame_at(10_000.0), (1, None));
    }

    #[test]
    fn partial_rectangles_disposal_and_translucent_over_are_coalesced() {
        let blend = decode_webp(include_bytes!("../tests/fixtures/blend.webp")).unwrap();
        let pixel = &blend.frames[1].image.0.rgba[..4];
        for (&actual, expected) in pixel.iter().zip([127u8, 0, 128, 255]) {
            assert!(actual.abs_diff(expected) <= 2, "unexpected blend {pixel:?}");
        }
        let partial = decode_webp(include_bytes!("../tests/fixtures/partial.webp")).unwrap();
        assert_eq!(partial.frames.len(), 3);
        assert_eq!(&partial.frames[1].image.0.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&partial.frames[1].image.0.rgba[40..44], &[0, 0, 255, 255]);
        assert_eq!(&partial.frames[2].image.0.rgba[..4], &[0, 255, 0, 255]);
        assert_eq!(&partial.frames[2].image.0.rgba[40..44], &[0, 0, 0, 0]);
    }

    #[test]
    fn malformed_input_and_zero_delay_are_safe() {
        assert!(decode_webp(b"not webp").is_err());
        assert!(decode_webp(&TWO[..20]).is_err());
        let mut bytes = TWO.to_vec();
        let frame = bytes.windows(4).position(|w| w == b"ANMF").unwrap();
        bytes[frame + 20..frame + 23].fill(0);
        assert_eq!(decode_webp(&bytes).unwrap().frames[0].delay_ms, 100);
    }

    #[test]
    fn frame_and_canvas_limits_are_enforced() {
        let mut huge = TWO.to_vec();
        let extended = huge.windows(4).position(|w| w == b"VP8X").unwrap();
        for offset in [12, 15] {
            huge[extended + offset..extended + offset + 3]
                .copy_from_slice(&4095u32.to_le_bytes()[..3]);
        }
        assert!(decode_webp(&huge).is_err());

        let frame = TWO.windows(4).position(|w| w == b"ANMF").unwrap();
        let length = u32::from_le_bytes(TWO[frame + 4..frame + 8].try_into().unwrap()) as usize;
        let encoded = &TWO[frame..frame + 8 + length + (length & 1)];
        let mut many = TWO[..frame].to_vec();
        for _ in 0..=crate::animated::MAX_FRAMES {
            many.extend_from_slice(encoded);
        }
        let length = (many.len() - 8) as u32;
        many[4..8].copy_from_slice(&length.to_le_bytes());
        assert!(decode_webp(&many).is_err());
    }
}
