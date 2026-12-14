//! Native WIC frame enumeration and metadata, without container repacking.

use windows::Win32::Foundation::WINCODEC_ERR_PROPERTYNOTFOUND;
#[cfg(feature = "animated-gif")]
use windows::Win32::Graphics::Imaging::GUID_ContainerFormatGif;
#[cfg(feature = "animated-webp")]
use windows::Win32::Graphics::Imaging::GUID_ContainerFormatWebp;
use windows::Win32::Graphics::Imaging::IWICMetadataQueryReader;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
#[cfg(feature = "animated-gif")]
use windows::Win32::System::Variant::VT_VECTOR;
use windows::Win32::System::Variant::{VT_UI1, VT_UI2, VT_UI4};
use windows::core::PCWSTR;

use crate::DecodeError;
#[cfg(feature = "animated-webp")]
use crate::animated::AnimationFrame;
use crate::animated::{AnimatedImage, canvas_bytes, error};
#[cfg(feature = "animated-gif")]
use crate::animated::{GifFrame, composite_gif};

use super::{rgba_frame, wic, with_decoder};

/// Own a native PROPVARIANT, including vector storage allocated by WIC.
struct Value(PROPVARIANT);

impl Drop for Value {
    fn drop(&mut self) {
        // SAFETY: this is an initialized PROPVARIANT owned by this wrapper;
        // no borrowed slice escapes the wrapper's lifetime.
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}

impl Value {
    fn query(reader: &IWICMetadataQueryReader, path: &str) -> Result<Option<Self>, DecodeError> {
        let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut value = Self(PROPVARIANT::default());
        // SAFETY: reader is live in with_decoder, path is NUL-terminated and
        // output points to initialized, writable PROPVARIANT storage.
        match unsafe { reader.GetMetadataByName(PCWSTR(path.as_ptr()), &mut value.0) } {
            Ok(()) => Ok(Some(value)),
            Err(e) if e.code() == WINCODEC_ERR_PROPERTYNOTFOUND => Ok(None),
            Err(e) => Err(wic("metadata", e)),
        }
    }

    fn number(&self) -> Result<u32, DecodeError> {
        // SAFETY: select the union arm only after checking its VARTYPE.
        unsafe {
            let value = &self.0.Anonymous.Anonymous;
            match value.vt {
                VT_UI1 => Ok(u32::from(value.Anonymous.bVal)),
                VT_UI2 => Ok(u32::from(value.Anonymous.uiVal)),
                VT_UI4 => Ok(value.Anonymous.ulVal),
                _ => Err(error("WIC animation metadata is not an unsigned integer")),
            }
        }
    }

    #[cfg(feature = "animated-gif")]
    fn bytes(&self) -> Result<&[u8], DecodeError> {
        // SAFETY: WIC owns a valid vector for this VARTYPE until Value drops.
        // Check the pointer and handle an empty vector before forming a slice.
        unsafe {
            let value = &self.0.Anonymous.Anonymous;
            if value.vt.0 != VT_UI1.0 | VT_VECTOR.0 {
                return Err(error("WIC animation metadata is not a byte vector"));
            }
            let vector = value.Anonymous.caub;
            if vector.cElems == 0 {
                return Ok(&[]);
            }
            if vector.pElems.is_null() || vector.cElems as usize > isize::MAX as usize {
                return Err(error("WIC returned a null metadata vector"));
            }
            Ok(std::slice::from_raw_parts(
                vector.pElems,
                vector.cElems as usize,
            ))
        }
    }
}

fn number(
    reader: &IWICMetadataQueryReader,
    path: &str,
    default: Option<u32>,
) -> Result<u32, DecodeError> {
    match Value::query(reader, path)? {
        Some(value) => value.number(),
        None => default.ok_or_else(|| error(format!("Missing WIC animation metadata: {path}"))),
    }
}

#[cfg(feature = "animated-gif")]
fn gif_plays(reader: &IWICMetadataQueryReader) -> Result<Option<u32>, DecodeError> {
    for index in 0.. {
        let prefix = format!("/[{index}]appext");
        let Some(application) = Value::query(reader, &format!("{prefix}/application"))? else {
            return Ok(Some(1));
        };
        let id = application.bytes()?;
        if id != b"NETSCAPE2.0" && id != b"ANIMEXTS1.0" {
            continue;
        }
        let data = Value::query(reader, &format!("{prefix}/data"))?
            .ok_or_else(|| error("Missing GIF loop extension data"))?;
        let bytes = data.bytes()?;
        if bytes.len() < 4 || bytes[0] < 3 || bytes[1] != 1 {
            return Err(error("Invalid GIF loop extension data"));
        }
        let repeats = u16::from_le_bytes([bytes[2], bytes[3]]);
        return Ok((repeats != 0).then_some(u32::from(repeats) + 1));
    }
    unreachable!()
}

#[cfg(feature = "animated-gif")]
pub(crate) fn decode_gif(bytes: &[u8]) -> Result<AnimatedImage, DecodeError> {
    with_decoder(bytes, |factory, decoder| {
        // SAFETY: all COM calls are synchronous inside with_decoder, on this
        // initialized thread; interfaces are released before apartment exit.
        unsafe {
            if decoder.GetContainerFormat().map_err(|e| wic("format", e))?
                != GUID_ContainerFormatGif
            {
                return Err(error("WIC animation decoder expected GIF"));
            }
            let count = decoder.GetFrameCount().map_err(|e| wic("frame count", e))? as usize;
            let metadata = decoder
                .GetMetadataQueryReader()
                .map_err(|e| wic("metadata reader", e))?;
            let width = number(&metadata, "/logscrdesc/Width", None)? as usize;
            let height = number(&metadata, "/logscrdesc/Height", None)? as usize;
            let size = canvas_bytes(width, height, count)?;
            let plays = gif_plays(&metadata)?;
            composite_gif(width, height, count, plays, |index| {
                let frame = decoder
                    .GetFrame(index as u32)
                    .map_err(|e| wic("frame", e))?;
                let metadata = frame
                    .GetMetadataQueryReader()
                    .map_err(|e| wic("frame metadata", e))?;
                let left = number(&metadata, "/imgdesc/Left", None)? as usize;
                let top = number(&metadata, "/imgdesc/Top", None)? as usize;
                let w = number(&metadata, "/imgdesc/Width", None)? as usize;
                let h = number(&metadata, "/imgdesc/Height", None)? as usize;
                if w == 0
                    || h == 0
                    || left > width
                    || top > height
                    || w > width - left
                    || h > height - top
                {
                    return Err(error("WIC GIF frame exceeds canvas"));
                }
                let disposal = number(&metadata, "/grctlext/Disposal", Some(0))?;
                if disposal > 3 {
                    return Err(error("Reserved GIF disposal method"));
                }
                let delay = number(&metadata, "/grctlext/Delay", Some(0))?;
                let pixels = rgba_frame(factory, &frame, Some(size))?;
                if pixels.width as usize != w || pixels.height as usize != h {
                    return Err(error("WIC GIF frame dimensions disagree with metadata"));
                }
                Ok(GifFrame {
                    pixels,
                    left,
                    top,
                    disposal: disposal as u8,
                    delay_ms: if delay == 0 {
                        100
                    } else {
                        u64::from(delay) * 10
                    },
                })
            })
        }
    })
}

#[cfg(feature = "animated-webp")]
pub(crate) fn decode_webp(bytes: &[u8]) -> Result<AnimatedImage, DecodeError> {
    with_decoder(bytes, |factory, decoder| {
        // SAFETY: native interfaces live and run only inside with_decoder's
        // apartment. WIC returns coalesced, full-canvas WebP frames.
        unsafe {
            if decoder.GetContainerFormat().map_err(|e| wic("format", e))?
                != GUID_ContainerFormatWebp
            {
                return Err(error("WIC animation decoder expected WebP"));
            }
            let count = decoder.GetFrameCount().map_err(|e| wic("frame count", e))? as usize;
            if count == 0 || count > crate::animated::MAX_FRAMES {
                return Err(error("Invalid WebP frame count"));
            }
            let metadata = decoder
                .GetMetadataQueryReader()
                .map_err(|e| wic("metadata", e))?;
            let plays = number(&metadata, "/ANIM/LoopCount", Some(1))?;
            let plays = (plays != 0).then_some(plays);
            let mut frames = Vec::with_capacity(count);
            let mut dimensions = None;
            for index in 0..count {
                let frame = decoder
                    .GetFrame(index as u32)
                    .map_err(|e| wic("frame", e))?;
                let (mut width, mut height) = (0, 0);
                frame
                    .GetSize(&mut width, &mut height)
                    .map_err(|e| wic("size", e))?;
                let size = canvas_bytes(width as usize, height as usize, count)?;
                if dimensions.is_some_and(|old| old != (width, height)) {
                    return Err(error("WIC WebP frame is not a full canvas"));
                }
                dimensions = Some((width, height));
                let metadata = frame
                    .GetMetadataQueryReader()
                    .map_err(|e| wic("frame metadata", e))?;
                let delay = number(
                    &metadata,
                    "/ANMF/FrameDuration",
                    if count == 1 { Some(100) } else { None },
                )?;
                frames.push(AnimationFrame::new(
                    rgba_frame(factory, &frame, Some(size))?,
                    u64::from(delay),
                ));
            }
            Ok(AnimatedImage::new(frames, plays))
        }
    })
}
