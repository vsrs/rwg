//! The default Windows decoder: WIC (Windows Imaging Component) - the OS's
//! own image codecs, via COM. No extra dependency, no codec-format
//! maintenance; see ADR-0042 for why this is the default over the portable
//! `image` crate on this platform.
//!
//! Every call decodes through a fresh `IWICImagingFactory` - this isn't a
//! hot path (`rwg-engine` decodes each URL at most once and caches the
//! result, see `resources::resolve_image`), so there's nothing worth caching
//! here.

use rwg_gfx::DecodedImage;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapDecoder,
    IWICBitmapFrameDecode, IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};

use crate::DecodeError;

#[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
#[path = "wic_animation.rs"]
mod animation;
#[cfg(feature = "animated-gif")]
pub(crate) use animation::decode_gif;
#[cfg(feature = "animated-webp")]
pub(crate) use animation::decode_webp;

pub(crate) fn decode(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    with_decoder(bytes, |factory, decoder| {
        // SAFETY: the callback runs inside with_decoder's COM apartment.
        let frame = unsafe { decoder.GetFrame(0) }.map_err(|e| wic("frame", e))?;
        rgba_frame(factory, &frame, None)
    })
}

struct Apartment(bool);

impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances this thread's successful CoInitializeEx call.
            unsafe { CoUninitialize() };
        }
    }
}

fn wic(what: &str, error: windows::core::Error) -> DecodeError {
    DecodeError(format!("WIC {what}: {error}"))
}

/// Run synchronously inside a COM apartment. The callback returns only owned
/// Rust data, so every COM object is released before apartment teardown.
fn with_decoder<T>(
    bytes: &[u8],
    decode: impl FnOnce(&IWICImagingFactory, &IWICBitmapDecoder) -> Result<T, DecodeError>,
) -> Result<T, DecodeError> {
    // COM is initialized per thread, and `decode` may run on one nothing
    // else has touched (a unit test; a worker thread; before any window
    // exists). `is_ok()` is true for both `S_OK` (we own this init) and
    // `S_FALSE` (already initialized, refcounted - we still own *a*
    // reference and must release it); it's false for `RPC_E_CHANGED_MODE`
    // (already initialized with a different apartment model by code we don't
    // own), in which case we must not `CoUninitialize` a reference we never
    // took, but COM is still usable for our synchronous, in-process calls.
    // SAFETY: COM initialisation for this thread; no arguments to uphold
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if init.is_err() && init != RPC_E_CHANGED_MODE {
        return Err(wic("COM init", windows::core::Error::from_hresult(init)));
    }
    let _apartment = Apartment(init.is_ok());
    // SAFETY: COM was initialised on this thread just above (either by us or, for
    // RPC_E_CHANGED_MODE, already by its owner)
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| wic("factory", e))?;
        let stream = factory.CreateStream().map_err(|e| wic("stream", e))?;
        stream
            .InitializeFromMemory(bytes)
            .map_err(|e| wic("stream init", e))?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(|e| wic("decoder", e))?;
        decode(&factory, &decoder)
    }
}

fn rgba_frame(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    limit: Option<usize>,
) -> Result<DecodedImage, DecodeError> {
    // SAFETY: called only inside with_decoder; frame and factory are live COM
    // objects on this thread, and CopyPixels receives a checked-size buffer.
    unsafe {
        // Convert to straight RGBA8 regardless of the source format's own pixel
        // layout (indexed, grayscale, premultiplied, ...) - one target format for
        // every codec, matching `rwg_gfx::DecodedImage`'s contract.
        let converter = factory
            .CreateFormatConverter()
            .map_err(|e| wic("converter", e))?;
        converter
            .Initialize(
                frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| wic("convert", e))?;

        let mut width = 0u32;
        let mut height = 0u32;
        converter
            .GetSize(&mut width, &mut height)
            .map_err(|e| wic("size", e))?;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| DecodeError("image too wide".into()))?;
        let len = (stride as usize)
            .checked_mul(height as usize)
            .ok_or_else(|| DecodeError("image too large".into()))?;
        if limit.is_some_and(|limit| len > limit) {
            return Err(DecodeError(
                "WIC frame exceeds animation canvas limit".into(),
            ));
        }
        let mut rgba = vec![0u8; len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut rgba)
            .map_err(|e| wic("copy", e))?;

        Ok(DecodedImage {
            width,
            height,
            rgba,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn decoding_does_not_uninitialize_a_callers_mta() {
        std::thread::spawn(|| {
            use std::io::Cursor;
            use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
            use windows::Win32::System::Com::*;
            let mut bytes = Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
                .write_to(&mut bytes, image::ImageFormat::Png)
                .unwrap();
            // SAFETY: this new thread owns this MTA initialization; the later
            // failed STA request adds no reference. Balance our MTA once.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
                assert_eq!(super::decode(bytes.get_ref()).unwrap().rgba, [1, 2, 3, 255]);
                assert_eq!(
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED),
                    RPC_E_CHANGED_MODE
                );
                CoUninitialize();
            }
        })
        .join()
        .unwrap();
    }
}
