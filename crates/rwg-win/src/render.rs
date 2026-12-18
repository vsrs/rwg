//! Direct2D / DirectWrite implementation of [`rwg_gfx::Canvas`] - the reference
//! backend that replays a [`rwg_gfx::DisplayList`].
//!
//! Uses `ID2D1HwndRenderTarget` (D2D 1.0) for the fewest moving parts - no
//! D3D11 / DXGI / DirectComposition (ADR-0010 / ADR-0015). Consequences: the
//! present is whole-surface (no dirty-rect present without a flip-model
//! swapchain) and borders are 4 rects.
//!
//! `box-shadow` gets a real gaussian blur without `ID2D1Effect`: [`crate::shadow`]
//! rasterises and blurs an A8 mask on the CPU, this module uploads it as an
//! `ID2D1Bitmap` and paints it via `FillOpacityMask`, caching the bitmap by
//! shape ([`Renderer::shadow_cache`]) so a list of identical boxes blurs once.
//!
//! `opacity` and a rounded `overflow` clip are real `PushLayer`s - the former
//! with `D2D1_LAYER_PARAMETERS.opacity`, the latter with a geometric mask
//! (`RoundedRectangleGeometry` when the corners are uniform, a closed
//! line/arc `PathGeometry` otherwise). `pop_clip` / `pop_opacity` consult
//! [`Renderer::layer_stack`] to `PopLayer` vs `PopAxisAlignedClip`.
//!
//! * **Damage-rect redraw** (ADR-0028): the target is created
//!   `RETAIN_CONTENTS`, so [`Renderer::render`] can `PushAxisAlignedClip` to the
//!   region `WM_PAINT` reports invalid and only primitives touching it
//!   rasterise; the rest keeps last frame.
//! * **Device loss**: `EndDraw` / `Resize` returning `D2DERR_RECREATE_TARGET`
//!   ([`is_recreate_target`]) means the whole `Renderer` must be rebuilt - the
//!   window does that, capped, on the next paint.
//! * **DPI**: the RT runs at `96 - dpi_scale` so the display list (engine DIP)
//!   maps to physical pixels.
//!
//! Text goes through `rwg-text`'s `DWriteText` (ADR-0011).
//!
//! # Safety
//!
//! Every Direct2D / DirectWrite method is `unsafe` in the `windows` crate.
//! In this module they are called only on COM objects the [`Renderer`] owns
//! (factory, render target, brush, cached bitmaps and geometries), from the
//! one thread that created them, with arguments that are values or
//! references to locals living for the duration of the call. D2D copies
//! what it keeps, or takes its own COM reference. Push/pop pairs are
//! tracked in `layer_stack`. Blocks that rely on anything more, such as raw
//! pointers into buffers, pixel pitches or an enumerator's lifetime rules,
//! say so in their own `SAFETY` comment.

#![allow(clippy::too_many_arguments)]

use rwg_geom::{Affine, Edges, Point, Rect, Size};
#[cfg(test)]
use rwg_gfx::GradientStop;
use rwg_gfx::{
    BorderSpec, Canvas, Corners, DecorationLine, DisplayList, FillRule, GlyphRun, Gradient,
    ImageHandle, LineCap, LineJoin, LineStyle, Path, PathEl, Stroke, TextRun,
};
use rwg_value::Color;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_ALPHA_MODE_STRAIGHT,
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_ALTERNATE, D2D1_FILL_MODE_WINDING,
    D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_BRUSH_PROPERTIES, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND,
    D2D1_CAP_STYLE_SQUARE, D2D1_DASH_STYLE_DASH, D2D1_DASH_STYLE_DOT, D2D1_DASH_STYLE_SOLID,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_EXTEND_MODE_WRAP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_GAMMA_2_2,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LAYER_OPTIONS_NONE, D2D1_LAYER_PARAMETERS,
    D2D1_LINE_JOIN_BEVEL, D2D1_LINE_JOIN_MITER, D2D1_LINE_JOIN_MITER_OR_BEVEL,
    D2D1_LINE_JOIN_ROUND, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES,
    D2D1_OPACITY_MASK_CONTENT_GRAPHICS, D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS,
    D2D1_PRIMITIVE_BLEND_COPY, D2D1_PRIMITIVE_BLEND_SOURCE_OVER, D2D1_QUADRATIC_BEZIER_SEGMENT,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_DEFAULT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Bitmap, ID2D1Brush,
    ID2D1DeviceContext, ID2D1Factory, ID2D1Geometry, ID2D1GeometrySink, ID2D1HwndRenderTarget,
    ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_COLOR_F, DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN, DWRITE_MEASURING_MODE_NATURAL,
    IDWriteFactory2, IDWriteFontFace,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM};
use windows::core::{Interface, Result};
// WIC / COM: only `new_offscreen`'s off-screen (WIC-backed) render target
// needs these - a real, `Hwnd`-backed `Renderer` never touches WIC or COM
// at all. Used by the tests and by `snapshot` (ADR-0198).
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows_numerics::{Matrix3x2, Vector2};

use rwg_text::DWriteText;

mod canvas;

/// `D2DERR_RECREATE_TARGET` - the D2D device is gone (driver reset, GPU
/// removed, TDR, ...) and every resource built from it must be recreated.
pub const D2DERR_RECREATE_TARGET: u32 = 0x8899_000C;

/// Does this error mean "throw away the `Renderer` and build a new one"?
pub fn is_recreate_target(e: &windows::core::Error) -> bool {
    e.code().0 as u32 == D2DERR_RECREATE_TARGET
}

/// COM is per-**thread**; [`Renderer::new_offscreen`] needs it (WIC's
/// `IWICImagingFactory` goes through `CoCreateInstance`) and may run on any
/// thread nothing else has touched - a `cargo test` harness runs each test
/// on its own thread from a pool, so a process-wide `std::sync::Once` here
/// would only initialize the *first* thread that happened to reach it,
/// leaving every other test's thread uninitialized (`CO_E_NOTINITIALIZED`,
/// caught by `draw_image_tiled_repeats_at_native_size` running on a
/// different thread than the other three tests). A `thread_local` instead:
/// once per thread, never torn down - fine for the tests and for a
/// `snapshot` (a window's UI thread has COM already, and asking again on it
/// is harmless); see `rwg-image::wic`'s per-*call* init/uninit for the
/// production decode path, which can't make that assumption (it runs on a
/// long-lived worker-pool thread, ADR-0041).
fn ensure_com_initialized() {
    thread_local! {
        static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    DONE.with(|done| {
        if !done.get() {
            // SAFETY: COM initialisation for this thread; no arguments to uphold, and a repeat
            // call is harmless
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            done.set(true);
        }
    });
}

fn colf(c: Color) -> D2D1_COLOR_F {
    // D2D expects straight (non-premultiplied) components here; alpha applied.
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

/// A `DWRITE_COLOR_F` (already 0..1 float components) as a D2D colour.
fn dw_colf(c: DWRITE_COLOR_F) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

fn rectf(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

fn mat(a: Affine) -> Matrix3x2 {
    Matrix3x2 {
        M11: a.a,
        M12: a.c,
        M21: a.b,
        M22: a.d,
        M31: a.tx,
        M32: a.ty,
    }
}

fn point2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// Whether the four radii are one: the `D2D1_ROUNDED_RECT` primitive draws
/// such a shape; anything else takes a path ([`Renderer::rounded_geometry`]).
fn uniform_corners(c: Corners) -> bool {
    (c.tl - c.tr).abs() < 0.01 && (c.tl - c.br).abs() < 0.01 && (c.tl - c.bl).abs() < 0.01
}

/// `rect` with every corner rounded by `r`. Zero degenerates to a plain
/// rect: `FillRoundedRectangle` with no radius draws the pixels
/// `FillRectangle` would.
fn rounded_rect(rect: Rect, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rectf(rect),
        radiusX: r,
        radiusY: r,
    }
}

/// Add one closed figure to `sink`: `rect` traced clockwise with an
/// elliptical corner `(rx, ry)` at each corner, in the order top-left,
/// top-right, bottom-right, bottom-left. A zero radius is a square corner.
///
/// # Safety
/// `sink` must be open (not yet closed).
unsafe fn add_rounded_figure(sink: &ID2D1GeometrySink, rect: Rect, radii: [(f32, f32); 4]) {
    let (l, t, r, b) = (rect.x, rect.y, rect.right(), rect.bottom());
    let [tl, tr, br, bl] = radii;
    let arc = |to: (f32, f32), (rx, ry): (f32, f32)| D2D1_ARC_SEGMENT {
        point: point2(to.0, to.1),
        size: D2D_SIZE_F {
            width: rx,
            height: ry,
        },
        rotationAngle: 0.0,
        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
        arcSize: D2D1_ARC_SIZE_SMALL,
    };
    // SAFETY: the caller's contract: `sink` is open; every argument is a
    // plain value living for the call
    unsafe {
        sink.BeginFigure(point2(l + tl.0, t), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLine(point2(r - tr.0, t));
        sink.AddArc(&arc((r, t + tr.1), tr));
        sink.AddLine(point2(r, b - br.1));
        sink.AddArc(&arc((r - br.0, b), br));
        sink.AddLine(point2(l + bl.0, b));
        sink.AddArc(&arc((l, b - bl.1), bl));
        sink.AddLine(point2(l, t + tl.1));
        sink.AddArc(&arc((l + tl.0, t), tl));
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    }
}

/// The inner edge of a border: `outer` less the `widths`, each corner's
/// radius less the widths of the two sides meeting there (CSS: an inner
/// corner is elliptical when those widths differ, square once the border
/// is thicker than the radius).
fn inner_border(outer: Rect, c: Corners, w: Edges) -> (Rect, [(f32, f32); 4]) {
    let inner = Rect::from_ltrb(
        outer.left() + w.left,
        outer.top() + w.top,
        outer.right() - w.right,
        outer.bottom() - w.bottom,
    );
    let rad = |r: f32, x: f32, y: f32| ((r - x).max(0.0), (r - y).max(0.0));
    (
        inner,
        [
            rad(c.tl, w.left, w.top),
            rad(c.tr, w.right, w.top),
            rad(c.br, w.right, w.bottom),
            rad(c.bl, w.left, w.bottom),
        ],
    )
}

/// CSS's own `linear-gradient()` angle-to-line algorithm: the line passes
/// through `rect`'s centre at `angle_deg` (0 = up, clockwise), long enough
/// that its two ends project exactly onto the box's opposite corners along
/// the gradient axis - the "magic formula" every browser uses, so a plain
/// `linear-gradient(45deg, red, blue)` looks the same here as anywhere else.
fn linear_gradient_line(rect: Rect, angle_deg: f32) -> (Point, Point) {
    let theta = angle_deg.to_radians();
    let (dx, dy) = (theta.sin(), -theta.cos());
    let length = (rect.w * theta.sin()).abs() + (rect.h * theta.cos()).abs();
    let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
    let half = length / 2.0;
    (
        Point::new(cx - dx * half, cy - dy * half),
        Point::new(cx + dx * half, cy + dy * half),
    )
}

/// A D2D "infinite" rectangle for a layer with no content-bounds constraint.
const INFINITE_RECT: D2D_RECT_F = D2D_RECT_F {
    left: -f32::MAX,
    top: -f32::MAX,
    right: f32::MAX,
    bottom: f32::MAX,
};

/// One entry on the clip / opacity nesting stack - `PopAxisAlignedClip` vs
/// `PopLayer` need different D2D calls, so the replay records which each
/// `Push*` used.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Frame {
    AxisClip,
    Layer,
}

/// Identifies a blurred `box-shadow` alpha mask by shape (not colour or
/// position - those are applied at blit time). Lengths are the CSS DIP values
/// quantised so a run of visually identical boxes shares one cached bitmap.
///
/// `scale_q` is in the key because the mask is rasterised at physical
/// resolution ([`crate::shadow`]): the same DIP shape on a 200 % monitor needs
/// a different, larger bitmap than on a 100 % one.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ShadowKey {
    w: u32,
    h: u32,
    tl: u32,
    tr: u32,
    br: u32,
    bl: u32,
    /// `blur` in half-DIP units (`round(blur * 2)`)
    blur2: u32,
    /// `dpi_scale` in percent (`round(scale * 100)`)
    scale_q: u32,
}

/// Identifies a **9-slice** shadow tile (`crate::shadow::nine_slice_tile`). It
/// depends only on the uniform corner radius, blur, and DPI - never on the
/// box's width/height - so it stays cached across a window resize.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct NineKey {
    /// corner radius in half-DIP units (`round(r * 2)`)
    r2: u32,
    /// `blur` in half-DIP units (`round(blur * 2)`)
    blur2: u32,
    /// `dpi_scale` in percent (`round(scale * 100)`)
    scale_q: u32,
}

/// A cached, uploaded shadow mask.
///
/// `bmp` is an A8 `ID2D1Bitmap` created at `96 - dpi_scale` DPI, so one texel
/// is one physical pixel. `pad`, `w`, `h` are that bitmap's size **in DIPs**
/// (physical px / `dpi_scale`) - the units `FillOpacityMask` wants for its
/// source and destination rectangles. The blit offsets its destination by
/// `-pad` so the shape box lands where the element is.
#[derive(Clone)]
struct CachedShadow {
    bmp: ID2D1Bitmap,
    pad: f32,
    w: f32,
    h: f32,
}

/// Owns the D2D device resources for one window.
///
/// `rt` is the base `ID2D1RenderTarget` interface, not the `Hwnd`-specific
/// one `new` actually creates - every paint method here only ever calls
/// base-interface methods, so storing the general type lets the test-only
/// `new_offscreen` (an off-screen, WIC-backed target with no window at all)
/// share every one of them; only [`Renderer::resize`] (an `Hwnd`-only
/// concept) needs to cast back. This is what makes a real, pixel-level
/// render possible from a `cargo test` - see the `tests` module at the
/// bottom of this file.
/// [`Renderer::glyph_scratch`]'s buffers.
#[derive(Default)]
struct GlyphScratch {
    indices: Vec<u16>,
    advances: Vec<f32>,
    offsets: Vec<DWRITE_GLYPH_OFFSET>,
}

pub struct Renderer {
    factory: ID2D1Factory,
    text: DWriteText,
    rt: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    size: Size,
    dpi_scale: f32,
    transform_stack: Vec<Affine>,
    /// clip + opacity nesting, so `pop_clip` / `pop_opacity` pop the right kind
    layer_stack: Vec<Frame>,
    /// full-size blurred `box-shadow` masks (the fallback for tiny boxes /
    /// per-corner radii), keyed by shape - dropped with the `Renderer` on
    /// device loss (the bitmaps are `rt`-owned)
    shadow_cache: std::collections::HashMap<ShadowKey, CachedShadow>,
    /// 9-slice shadow tiles - one per `(radius, blur, scale)`, reused for every
    /// box size, so a resize is a cache hit
    nine_cache: std::collections::HashMap<NineKey, CachedShadow>,
    /// Byte-bounded uploads. Device loss drops the whole cache (ADR-0334).
    image_cache: rwg_gfx::ImageUploads<ID2D1Bitmap>,
    /// a glyph run's indices / advances / offsets, built for each
    /// `DrawGlyphRun` and kept between runs: no allocation per run once
    /// they've grown to the longest (SV-33, ADR-0152)
    glyph_scratch: GlyphScratch,
    /// D2D/device failures (bitmap upload, gradient/stroke-style creation,
    /// device loss) reported here instead of straight to stderr, so a host
    /// that sets a `Document`'s diagnostics sees rendering problems in the
    /// same place as CSS/script ones.
    diagnostics: rwg_diagnostics::Diagnostics,
}

impl Renderer {
    pub fn new(
        hwnd: HWND,
        size: Size,
        dpi_scale: f32,
        diagnostics: rwg_diagnostics::Diagnostics,
        #[cfg(feature = "vsync")] immediate: bool,
    ) -> Result<Renderer> {
        let text = DWriteText::new()?;
        let options = D2D1_PRESENT_OPTIONS_RETAIN_CONTENTS;
        #[cfg(feature = "vsync")]
        let options = if immediate {
            options | windows::Win32::Graphics::Direct2D::D2D1_PRESENT_OPTIONS_IMMEDIATELY
        } else {
            options
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the HWND is the caller's live window
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;

            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * dpi_scale,
                dpiY: 96.0 * dpi_scale,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: (size.w * dpi_scale).round().max(1.0) as u32,
                    height: (size.h * dpi_scale).round().max(1.0) as u32,
                },
                presentOptions: options,
            };
            // Known, low-priority cosmetic gap: `ID2D1HwndRenderTarget`
            // presents via GDI-style BitBlt, not a true DXGI flip-model swap
            // chain -- during a live interactive resize this can show a
            // stale/stretched frame for one composited tick right at the
            // edge that's actively changing, before `Resize` + the next
            // synchronous `render_now` catch up. Reported live for
            // `type=custom`'s own title strip specifically (its buttons sit
            // right at the resizing edge); every other backend limitation
            // this session hit had a real fix, this one's actual fix is a
            // bigger swap: a DXGI swap chain + `ID2D1DeviceContext` instead
            // of this simpler `ID2D1HwndRenderTarget`. Not pursued -- purely
            // cosmetic, and only during the drag itself.
            let rt = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            let brush = rt.CreateSolidColorBrush(&colf(Color::BLACK), None)?;
            let rt: ID2D1RenderTarget = rt.cast()?;

            Ok(Renderer {
                factory,
                text,
                rt,
                brush,
                size,
                dpi_scale,
                transform_stack: Vec::new(),
                layer_stack: Vec::new(),
                shadow_cache: std::collections::HashMap::new(),
                nine_cache: std::collections::HashMap::new(),
                image_cache: Default::default(),
                glyph_scratch: GlyphScratch::default(),
                diagnostics,
            })
        }
    }

    /// A `Renderer` backed by an off-screen `width x height` WIC bitmap
    /// instead of a window - same paint code, same D2D calls, but a
    /// `cargo test` can create one with no `HWND` at all and read the
    /// rendered pixels straight back afterward (see the `tests` module
    /// below). No DPI scaling (always 96 DPI / scale 1.0) and
    /// [`Renderer::resize`] isn't meaningful on it (nothing calls it).
    #[cfg(test)]
    fn new_offscreen(width: u32, height: u32) -> Result<(Renderer, IWICBitmap)> {
        Self::new_offscreen_scaled(Size::new(width as f32, height as f32), 1.0)
    }

    /// [`new_offscreen`](Self::new_offscreen) `size` DIPs at `scale` device
    /// pixels per DIP: the bitmap is `size x scale` pixels, drawn at
    /// `96 x scale` DPI, as a window on a monitor of that scale would be
    /// (ADR-0198).
    pub(crate) fn new_offscreen_scaled(size: Size, scale: f32) -> Result<(Renderer, IWICBitmap)> {
        let width = (size.w * scale).round().max(1.0) as u32;
        let height = (size.h * scale).round().max(1.0) as u32;
        ensure_com_initialized();
        let text = DWriteText::new()?;
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the render target holds its own COM reference on the WIC
        // bitmap it draws into
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnDemand,
            )?;
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = factory.CreateWicBitmapRenderTarget(&bitmap, &rt_props)?;
            let brush = rt.CreateSolidColorBrush(&colf(Color::BLACK), None)?;

            Ok((
                Renderer {
                    factory,
                    text,
                    rt,
                    brush,
                    size,
                    dpi_scale: scale,
                    transform_stack: Vec::new(),
                    layer_stack: Vec::new(),
                    shadow_cache: std::collections::HashMap::new(),
                    nine_cache: std::collections::HashMap::new(),
                    image_cache: Default::default(),
                    glyph_scratch: GlyphScratch::default(),
                    diagnostics: rwg_diagnostics::Diagnostics::default(),
                },
                bitmap,
            ))
        }
    }

    /// Resize the swap surface. `Err` means the device was lost
    /// (`D2DERR_RECREATE_TARGET`) - the caller must rebuild the `Renderer`.
    pub fn resize(&mut self, size: Size, dpi_scale: f32) -> Result<()> {
        // A DPI change (window dragged to another monitor) invalidates every
        // cached shadow mask - they were rasterised at the old physical
        // resolution. The `scale_q` in each key would already keep them from
        // being reused, but drop them now so the maps don't carry dead weight.
        if (dpi_scale - self.dpi_scale).abs() > f32::EPSILON {
            self.shadow_cache.clear();
            self.nine_cache.clear();
        }
        self.size = size;
        self.dpi_scale = dpi_scale;
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            self.rt.SetDpi(96.0 * dpi_scale, 96.0 * dpi_scale);
            // `Resize` is `Hwnd`-only (an off-screen target has no window to
            // track) - every real `Renderer` is one under the hood (only
            // `testing::render_pixels` builds the other kind, and never
            // calls `resize`), so this cast always succeeds in practice.
            self.rt
                .cast::<ID2D1HwndRenderTarget>()?
                .Resize(&D2D_SIZE_U {
                    width: (size.w * dpi_scale).round().max(1.0) as u32,
                    height: (size.h * dpi_scale).round().max(1.0) as u32,
                })
        }
    }

    /// Clear and replay the display list. Report failed submissions so they
    /// are excluded from frame statistics. Only D2DERR_RECREATE_TARGET
    /// requires the caller to rebuild the renderer and retry.
    ///
    /// `clip` (client DIPs, converted from `WM_PAINT`'s `rcPaint`) bounds
    /// the redraw: the render target is created `RETAIN_CONTENTS`, so pixels
    /// outside `clip` keep last frame's contents and only primitives touching
    /// `clip` rasterize. `None` redraws the whole surface. This is the backend
    /// half of ADR-0028's damage rect.
    /// `clear: None` clears to fully transparent instead of an opaque color -
    /// part of what `type=system` needs (ADR-0058 point 10): DWM composites
    /// its own caption background (Mica included) and the native caption
    /// buttons into the extended-frame margin *only* as long as the app's
    /// own presented surface is transparent there, not opaque.
    ///
    /// `punch` (engine/logical px, full surface width x the real caption
    /// height) forces that whole rect back to transparent *after* `list`
    /// replays, regardless of what just painted there. This has to be a
    /// blanket, post-paint, screen-space rule, not a per-element style rule -
    /// an earlier attempt forced `background_color: transparent` on every
    /// element inside the `<title>` subtree specifically, which missed
    /// `<body>`/`<html>`'s own background (not part of that subtree, but
    /// still laid out to cover the same rows, per ordinary CSS: `html,
    /// body { height: 100% }` is enough) and so still suppressed the
    /// buttons in practice. `clear: None` alone isn't enough either - with
    /// no `punch`, `<body>`'s opaque background still paints back over the
    /// transparent base after `list.replay`. Only the combination of a
    /// transparent base `Clear` *and* this unconditional post-paint punch,
    /// keyed on screen position rather than which element painted there,
    /// reliably lets DWM's own paint through.
    ///
    /// `preserve` (a [`rwg_gfx::NodeSpan`]'s `owner` key - see
    /// `rwg_dom::node_key`) is the chrome `<title>`'s own subtree: `punch`'s
    /// blanket erase would otherwise also wipe out its *foreground* content
    /// (the brand text, any icons) along with whatever background it's
    /// erasing - found live, the moment `punch` first shipped ("why did the
    /// title text disappear"). If a span with this owner exists, its
    /// commands are replayed a second time, on top of the freshly-punched
    /// rect, via [`DisplayList::replay_range_foreground`] - everything except
    /// its own background paints back, background does not (ADR-0058 point
    /// 10: a `type=system` title's background must never show, even if the
    /// author set one; that's `rwg-engine`'s `engine.chrome` diagnostic
    /// warning's job to flag, not this code's to silently honor).
    pub fn render(
        &mut self,
        clear: Option<Color>,
        list: &DisplayList,
        clip: Option<Rect>,
        punch: Option<Rect>,
        preserve: Option<u64>,
    ) -> Result<()> {
        if std::env::var_os("RWG_WIN_DEBUG").is_some() {
            let mut dump = format!(
                "render {} cmds, surface {:?}, clip {clip:?}",
                list.len(),
                self.size
            );
            for c in list {
                dump.push_str(&format!("\n  {c:?}"));
            }
            self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Trace,
                "win.render",
                dump,
            ));
        }
        let clip = clip.filter(|c| {
            // a clip covering the whole surface is just overhead
            c.x > 0.5
                || c.y > 0.5
                || c.right() < self.size.w - 0.5
                || c.bottom() < self.size.h - 0.5
        });
        self.transform_stack.clear();
        self.layer_stack.clear();
        // text over a box's material is over cleared pixels: ClearType's
        // colour fringes would show there, so a frame with any is grayscale
        // (ADR-0271)
        let materials = list.has_materials();
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            self.rt.BeginDraw();
            self.rt.SetTextAntialiasMode(if materials {
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE
            } else {
                D2D1_TEXT_ANTIALIAS_MODE_DEFAULT
            });
            self.rt.SetTransform(&mat(Affine::IDENTITY));
            if let Some(c) = clip {
                // ALIASED: the damage clip is a hard pixel boundary. With
                // PER_PRIMITIVE the soft edge leaves the outermost ~1px only
                // half-cleared / half-repainted, so a faint outer box-shadow
                // ring there ghosts.
                self.rt
                    .PushAxisAlignedClip(&rectf(c), D2D1_ANTIALIAS_MODE_ALIASED);
            }
            match clear {
                Some(c) => self.rt.Clear(Some(&colf(c))),
                None => self.rt.Clear(None),
            }
        }
        // A full redraw (including page scroll) still has a finite target.
        // At the replay index threshold, prune offscreen blocks even when
        // no native damage clip is needed (ADR-0348).
        let replay_bounds = clip
            .or_else(|| (list.len() >= 1024).then(|| Rect::new(0., 0., self.size.w, self.size.h)));
        if let Some(rect) = replay_bounds {
            // Expand only the CPU test for antialiasing and glyph rasterization.
            let damage = rect.inflate(Edges::all(2.0 / self.dpi_scale));
            list.replay_clipped(self, damage);
        } else {
            list.replay(self);
        }
        if clip.is_some() {
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); pops the clip pushed above
            unsafe { self.rt.PopAxisAlignedClip() };
        }
        if let Some(hole) = punch {
            // See `render`'s own doc comment: unconditional, screen-space,
            // applied after every single frame regardless of `clip` - the
            // damage-rect optimization above must never let a partial
            // repaint skip re-punching this, since whatever the author's
            // CSS painted (anywhere in the document, not just inside the
            // chrome title) can cover it right back up.
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            unsafe {
                self.rt
                    .PushAxisAlignedClip(&rectf(hole), D2D1_ANTIALIAS_MODE_ALIASED);
                self.rt.Clear(None);
                if let Some(key) = preserve
                    && let Some(span) = list.spans().iter().find(|s| s.owner == key)
                {
                    list.replay_range_foreground(self, span.start as usize..span.end as usize);
                }
                self.rt.PopAxisAlignedClip();
            }
        }
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); closes the BeginDraw above
        let end = unsafe { self.rt.EndDraw(None, None) };
        match end {
            Ok(()) => Ok(()),
            Err(e) if is_recreate_target(&e) => {
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Warn,
                    "win.render",
                    "D2DERR_RECREATE_TARGET; rebuilding renderer".to_string(),
                ));
                Err(e)
            }
            Err(e) => {
                // transient (e.g. a bad primitive) - drop this frame, keep the RT
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    "win.render",
                    format!(
                        "EndDraw failed hr=0x{:08X} ({e}); frame dropped",
                        e.code().0 as u32
                    ),
                ));
                Err(e)
            }
        }
    }

    fn set_brush(&self, c: Color) {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.brush.SetColor(&colf(c)) }
    }

    /// A dashed/dotted `ID2D1StrokeStyle` for [`Renderer::draw_decoration_line`]
    /// (ADR-0048) - `None` means "use D2D's own default" (solid, flat caps),
    /// which is exactly right for `LineStyle::Solid`/`Double` (both are drawn
    /// as plain `DrawLine` calls). D2D's built-in `DOT`/`DASH` patterns already
    /// scale with the stroke width passed to `DrawLine`, so no explicit dash
    /// array is needed.
    fn decoration_stroke_style(&self, style: LineStyle) -> Option<ID2D1StrokeStyle> {
        let (dash_style, cap) = match style {
            LineStyle::Dotted => (D2D1_DASH_STYLE_DOT, D2D1_CAP_STYLE_ROUND),
            LineStyle::Dashed => (D2D1_DASH_STYLE_DASH, D2D1_CAP_STYLE_FLAT),
            _ => return None,
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: cap,
            endCap: cap,
            dashCap: cap,
            lineJoin: D2D1_LINE_JOIN_MITER,
            miterLimit: 10.0,
            dashStyle: dash_style,
            dashOffset: 0.0,
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        match unsafe { self.factory.CreateStrokeStyle(&props, None) } {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("rwg-win: CreateStrokeStyle failed: {e}");
                None
            }
        }
    }

    /// `path` as a Direct2D geometry (ADR-0273); `rule` sets how a fill
    /// covers it (a stroke ignores it). A segment after a `Close` with no
    /// `MoveTo` starts a figure at the closed one's start, as the path's
    /// builder has it.
    fn path_geometry(&self, path: &Path, rule: FillRule) -> Result<ID2D1PathGeometry> {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        let geom = unsafe { self.factory.CreatePathGeometry()? };
        // SAFETY: as above; the sink is closed before the geometry is used
        unsafe {
            let sink = geom.Open()?;
            sink.SetFillMode(match rule {
                FillRule::NonZero => D2D1_FILL_MODE_WINDING,
                FillRule::EvenOdd => D2D1_FILL_MODE_ALTERNATE,
            });
            let pt = |p: Point| point2(p.x, p.y);
            let (mut start, mut open) = (Point::new(0.0, 0.0), false);
            let begin = |sink: &ID2D1GeometrySink, open: &mut bool, at: Point| {
                if !*open {
                    sink.BeginFigure(pt(at), D2D1_FIGURE_BEGIN_FILLED);
                    *open = true;
                }
            };
            for el in path.elements() {
                match *el {
                    PathEl::MoveTo(p) => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_OPEN);
                            open = false;
                        }
                        start = p;
                        begin(&sink, &mut open, p);
                    }
                    PathEl::LineTo(p) => {
                        begin(&sink, &mut open, start);
                        sink.AddLine(pt(p));
                    }
                    PathEl::QuadTo(c, p) => {
                        begin(&sink, &mut open, start);
                        sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                            point1: pt(c),
                            point2: pt(p),
                        });
                    }
                    PathEl::CubicTo(c1, c2, p) => {
                        begin(&sink, &mut open, start);
                        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
                            point1: pt(c1),
                            point2: pt(c2),
                            point3: pt(p),
                        });
                    }
                    PathEl::Close => {
                        if open {
                            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                            open = false;
                        }
                    }
                }
            }
            if open {
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
            }
            sink.Close()?;
        }
        Ok(geom)
    }

    /// The `ID2D1StrokeStyle` for `stroke`'s joins and caps (ADR-0273);
    /// `None` if Direct2D refuses one (the default style draws then).
    fn path_stroke_style(&self, stroke: &Stroke) -> Option<ID2D1StrokeStyle> {
        let cap = match stroke.cap {
            LineCap::Butt => D2D1_CAP_STYLE_FLAT,
            LineCap::Round => D2D1_CAP_STYLE_ROUND,
            LineCap::Square => D2D1_CAP_STYLE_SQUARE,
        };
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: cap,
            endCap: cap,
            dashCap: cap,
            // SVG's miter: a bevel past the limit, not a clipped point
            lineJoin: match stroke.join {
                LineJoin::Miter => D2D1_LINE_JOIN_MITER_OR_BEVEL,
                LineJoin::Round => D2D1_LINE_JOIN_ROUND,
                LineJoin::Bevel => D2D1_LINE_JOIN_BEVEL,
            },
            miterLimit: stroke.miter_limit,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.factory.CreateStrokeStyle(&props, None) }.ok()
    }

    /// A real bezier path tracing a sine-like wave from `p0` to `p1`
    /// (`text-decoration-style: wavy`, ADR-0048) - not a rect/zigzag
    /// approximation. `p0.y` must equal `p1.y` (decoration lines are always
    /// horizontal - text never runs vertically in this engine). `amplitude`/
    /// `wavelength` default to `thickness`-derived values (`None`) when
    /// neither `text-decoration-wavy-amplitude` nor `-wavelength` (rwg
    /// extensions, not CSS, ADR-0049) overrides them - CSS itself gives wavy
    /// no exact shape, so every browser already picks its own default.
    fn wavy_path(
        &self,
        p0: Vector2,
        p1: Vector2,
        thickness: f32,
        amplitude: Option<f32>,
        wavelength: Option<f32>,
    ) -> Result<ID2D1PathGeometry> {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        let geom = unsafe { self.factory.CreatePathGeometry()? };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        let sink = unsafe { geom.Open()? };
        let amplitude = amplitude.unwrap_or(thickness * 0.9).max(0.5);
        let half_period = wavelength.map_or(thickness * 2.5, |wl| wl / 2.0).max(1.0);
        let dx = p1.X - p0.X;
        let len = dx.abs();
        let dir = if dx >= 0.0 { 1.0 } else { -1.0 };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the sink is closed before the geometry is used
        unsafe {
            sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
            let mut x = 0.0f32;
            let mut up = true; // which side of the centreline the next crest bows to
            while x < len {
                let seg = half_period.min(len - x);
                let peak_x = x + seg * 0.5;
                let peak_y = if up { -amplitude } else { amplitude };
                let end_x = x + seg;
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: Vector2 {
                        X: p0.X + dir * peak_x,
                        Y: p0.Y + peak_y,
                    },
                    point2: Vector2 {
                        X: p0.X + dir * end_x,
                        Y: p0.Y,
                    },
                });
                x = end_x;
                up = !up;
            }
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
        }
        Ok(geom)
    }

    /// Expand a colour font (COLR / CBDT / sbix - emoji, colour flags) into its
    /// layers via `IDWriteFactory2::TranslateColorGlyphRun` and draw each with
    /// its own colour (ADR-0040). Returns `false` when the run carries no colour
    /// data (`DWRITE_E_NOCOLOR`) or the factory is too old - the caller then
    /// does a plain `DrawGlyphRun`. Leaves the shared brush back on `fg`.
    ///
    /// # Safety
    /// `run` must be a valid `DWRITE_GLYPH_RUN` living for the call.
    unsafe fn draw_color_glyph_run(
        &mut self,
        run: &DWRITE_GLYPH_RUN,
        bx: f32,
        by: f32,
        fg: Color,
    ) -> bool {
        let Ok(f2) = self.text.factory().cast::<IDWriteFactory2>() else {
            return false;
        };
        // SAFETY: `run` is valid for this call (the function's own contract); the other arguments
        // are plain values
        let enumerator = match unsafe {
            f2.TranslateColorGlyphRun(bx, by, run, None, DWRITE_MEASURING_MODE_NATURAL, None, 0)
        } {
            Ok(e) => e,
            Err(_) => return false, // not a colour glyph run
        };
        loop {
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            match unsafe { enumerator.MoveNext() } {
                Ok(more) if more.as_bool() => {}
                _ => break,
            }
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety")
            let Ok(cr) = (unsafe { enumerator.GetCurrentRun() }) else {
                break;
            };
            if cr.is_null() {
                break;
            }
            // SAFETY: GetCurrentRun returned non-null (checked above); the run it points to stays
            // valid until the next MoveNext, and `cr` isn't used past this iteration
            let cr = unsafe { &*cr };
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); `cr.glyphRun` is valid for this iteration, as above
            unsafe {
                if cr.paletteIndex == 0xFFFF {
                    self.brush.SetColor(&colf(fg));
                } else {
                    self.brush.SetColor(&dw_colf(cr.runColor));
                }
                self.rt.DrawGlyphRun(
                    Vector2 {
                        X: cr.baselineOriginX,
                        Y: cr.baselineOriginY,
                    },
                    &cr.glyphRun,
                    &self.brush,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.brush.SetColor(&colf(fg)) };
        true
    }

    fn current_transform(&self) -> Affine {
        self.transform_stack
            .iter()
            .copied()
            .fold(Affine::IDENTITY, |acc, m| acc * m)
    }

    fn apply_transform(&self) {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe { self.rt.SetTransform(&mat(self.current_transform())) }
    }
}

impl Renderer {
    /// Fallback `box-shadow` for when a real blurred mask would be too large to
    /// rasterise (or the bitmap upload failed): a few translucent rounded rects
    /// of increasing size / decreasing alpha. Cheap, blur-less.
    fn box_shadow_stacked(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
    ) {
        let base = rect.inflate(rwg_geom::Edges::all(spread)).translate(offset);
        let steps = if blur > 0.5 { 5 } else { 1 };
        let a0 = color.a as f32;
        for i in 0..steps {
            let t = i as f32 / steps as f32; // 0..~1
            let grow = blur * t;
            let r = base.inflate(rwg_geom::Edges::all(grow));
            let cr = Corners {
                tl: corners.tl + grow,
                tr: corners.tr + grow,
                br: corners.br + grow,
                bl: corners.bl + grow,
            };
            let alpha = (a0 * (1.0 - t) * 0.5 / steps as f32 * 3.0).clamp(0.0, 255.0) as u8;
            if alpha > 0 {
                self.fill_round_rect(r, cr, color.with_alpha(alpha));
            }
        }
    }

    /// The uploaded `ID2D1Bitmap` for `image`, uploading it the first time
    /// this exact `Arc` (pointer identity, `image_cache`'s key) is seen.
    fn image_bitmap(&mut self, image: &ImageHandle) -> Option<ID2D1Bitmap> {
        if let Some(bmp) = self.image_cache.get(image) {
            return Some(bmp.clone());
        }
        let bmp = self.upload_image(&image.0)?;
        self.image_cache.insert(image, bmp.clone());
        Some(bmp)
    }

    /// RGBA8 straight-alpha pixels -> an `ID2D1Bitmap`. D2D has no RGBA pixel
    /// format, only BGRA (`DXGI_FORMAT_B8G8R8A8_UNORM`), so this swaps R/B
    /// per pixel into a scratch buffer before `CreateBitmap` - a one-time
    /// cost per distinct image, not per frame (see [`Self::image_bitmap`]).
    /// It also premultiplies: `CreateBitmap` on this render target rejects
    /// `B8G8R8A8_UNORM` + `D2D1_ALPHA_MODE_STRAIGHT` outright
    /// (`D2DERR_UNSUPPORTED_PIXEL_FORMAT`) - premultiplied is the format it
    /// actually accepts, matching the render target's own pixel format.
    fn upload_image(&self, img: &rwg_gfx::DecodedImage) -> Option<ID2D1Bitmap> {
        let mut bgra = img.rgba.clone();
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // RGBA -> BGRA
            let a = px[3] as u16;
            px[0] = (px[0] as u16 * a / 255) as u8;
            px[1] = (px[1] as u16 * a / 255) as u8;
            px[2] = (px[2] as u16 * a / 255) as u8;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); `bgra` holds `width * height` pixels at a pitch of `width * 4`,
        // and D2D copies it
        let result = unsafe {
            self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: img.width,
                    height: img.height,
                },
                Some(bgra.as_ptr() as *const _),
                img.width * 4,
                &props,
            )
        };
        match result {
            Ok(bmp) => Some(bmp),
            Err(e) => {
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Error,
                    "win.render",
                    format!(
                        "CreateBitmap failed for a {}x{} image: {e}",
                        img.width, img.height
                    ),
                ));
                None
            }
        }
    }

    /// Upload an A8 [`crate::shadow::ShadowMask`] as an `ID2D1Bitmap` at
    /// `96*sc` DPI (one texel = one physical pixel), returning it with its
    /// size / padding converted to DIPs - the units `FillOpacityMask` wants.
    fn upload_shadow(&self, m: &crate::shadow::ShadowMask, sc: f32) -> Option<CachedShadow> {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_STRAIGHT,
            },
            dpiX: 96.0 * sc,
            dpiY: 96.0 * sc,
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the mask holds `w * h` bytes at a pitch of `w`, and D2D copies
        // it
        let bmp = unsafe {
            self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: m.w as u32,
                    height: m.h as u32,
                },
                Some(m.a8.as_ptr() as *const _),
                m.w as u32,
                &props,
            )
        }
        .ok()?;
        Some(CachedShadow {
            bmp,
            pad: m.pad as f32 / sc,
            w: m.w as f32 / sc,
            h: m.h as f32 / sc,
        })
    }

    /// Outset `box-shadow` via a **9-slice** of a size-independent tile
    /// ([`crate::shadow::nine_slice_tile`]): 4 corners blitted 1:1, 4 edges and
    /// the centre stretched to the box. `shape` is the spread-grown border box
    /// (DIP), `r` its uniform corner radius, `sc` the DPI scale. The tile is
    /// cached per `(r, blur, sc)`, so a window resize never re-rasterises.
    fn box_shadow_9slice(
        &mut self,
        shape: Rect,
        r: f32,
        color: Color,
        offset: Point,
        blur: f32,
        sc: f32,
    ) {
        let key = NineKey {
            r2: (r * 2.0).round() as u32,
            blur2: (blur * 2.0).round() as u32,
            scale_q: (sc * 100.0).round() as u32,
        };
        if !self.nine_cache.contains_key(&key) {
            let m = crate::shadow::nine_slice_tile(r, blur, sc);
            let Some(cs) = self.upload_shadow(&m, sc) else {
                // upload failed - cheap fallback
                let c = Corners {
                    tl: r,
                    tr: r,
                    br: r,
                    bl: r,
                };
                return self.box_shadow_stacked(shape, c, color, offset, blur, 0.0);
            };
            if self.nine_cache.len() >= 128 {
                self.nine_cache.clear();
            }
            self.nine_cache.insert(key, cs);
        }
        let cs = self.nine_cache.get(&key).unwrap().clone();

        // tile geometry, DIP. `td` = tile side; `si` = corner slice (both src
        // and dst) = pad + r_px; the stretchable centre strip is 1 physical px.
        let td = cs.w;
        let si = (td - 1.0 / sc) / 2.0;
        let mid = td - 2.0 * si; // 1 / sc

        // outer shadow rect (box + blur reach), shifted by `offset`
        let o = Rect::new(
            shape.x + offset.x - cs.pad,
            shape.y + offset.y - cs.pad,
            shape.w + 2.0 * cs.pad,
            shape.h + 2.0 * cs.pad,
        );
        if o.w <= 2.0 * si || o.h <= 2.0 * si {
            return; // degenerate (guarded by the caller, but be safe)
        }
        let (ox, oy, ow, oh) = (o.x, o.y, o.w, o.h);

        self.set_brush(color);
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let blit = |sx: f32, sy: f32, sw: f32, sh: f32, dx: f32, dy: f32, dw: f32, dh: f32| {
                self.rt.FillOpacityMask(
                    &cs.bmp,
                    &self.brush,
                    D2D1_OPACITY_MASK_CONTENT_GRAPHICS,
                    Some(&rectf(Rect::new(dx, dy, dw, dh))),
                    Some(&D2D_RECT_F {
                        left: sx,
                        top: sy,
                        right: sx + sw,
                        bottom: sy + sh,
                    }),
                );
            };
            // 4 corners (1:1)
            blit(0.0, 0.0, si, si, ox, oy, si, si);
            blit(td - si, 0.0, si, si, ox + ow - si, oy, si, si);
            blit(0.0, td - si, si, si, ox, oy + oh - si, si, si);
            blit(td - si, td - si, si, si, ox + ow - si, oy + oh - si, si, si);
            // 4 edges (one axis stretched)
            blit(si, 0.0, mid, si, ox + si, oy, ow - 2.0 * si, si);
            blit(
                si,
                td - si,
                mid,
                si,
                ox + si,
                oy + oh - si,
                ow - 2.0 * si,
                si,
            );
            blit(0.0, si, si, mid, ox, oy + si, si, oh - 2.0 * si);
            blit(
                td - si,
                si,
                si,
                mid,
                ox + ow - si,
                oy + si,
                si,
                oh - 2.0 * si,
            );
            // centre (both axes stretched) - visible only under a translucent box
            blit(
                si,
                si,
                mid,
                mid,
                ox + si,
                oy + si,
                ow - 2.0 * si,
                oh - 2.0 * si,
            );
            self.rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
    }

    /// `PushLayer` with an optional geometric mask and/or `opacity`, and record
    /// it on [`layer_stack`](Self::layer_stack). The mask geometry is defined in
    /// the current transform space (same as `PushAxisAlignedClip`'s rect).
    fn push_layer(&mut self, opacity: f32, mask: Option<ID2D1Geometry>) {
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: INFINITE_RECT,
            geometricMask: std::mem::ManuallyDrop::new(mask),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: mat(Affine::IDENTITY),
            opacity,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); D2D takes its own reference on the mask, ours is released right
        // after
        unsafe { self.rt.PushLayer(&params, None) };
        // D2D took its own ref on the mask - release ours.
        drop(std::mem::ManuallyDrop::into_inner(params.geometricMask));
        self.layer_stack.push(Frame::Layer);
    }

    /// A border with rounded corners that one stroke can't draw: the ring
    /// between its outer and inner edge (`inner_border`), filled in one go
    /// when the four sides share a colour, else side by side, each masked to
    /// its trapezoid between the outer and inner corners.
    fn fill_rounded_border(&mut self, outer: Rect, c: Corners, b: &BorderSpec) {
        let w = b.widths;
        let (inner, inner_radii) = inner_border(outer, c, w);
        let Ok(ring) = self.ring_geometry(outer, c, inner, inner_radii) else {
            return;
        };
        let colours = [b.color_top, b.color_right, b.color_bottom, b.color_left];
        if colours.iter().all(|&k| k == b.color_top) {
            if b.color_top.a > 0 {
                self.set_brush(b.color_top);
                // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the
                // call (module docs, "Safety")
                unsafe { self.rt.FillGeometry(&ring, &self.brush, None) }
            }
            return;
        }
        let (l, t, r, bt) = (outer.x, outer.y, outer.right(), outer.bottom());
        let (il, it, ir, ib) = (l + w.left, t + w.top, r - w.right, bt - w.bottom);
        let sides = [
            (w.top, b.color_top, [(l, t), (r, t), (ir, it), (il, it)]),
            (
                w.right,
                b.color_right,
                [(r, t), (r, bt), (ir, ib), (ir, it)],
            ),
            (
                w.bottom,
                b.color_bottom,
                [(r, bt), (l, bt), (il, ib), (ir, ib)],
            ),
            (w.left, b.color_left, [(l, bt), (l, t), (il, it), (il, ib)]),
        ];
        for (width, colour, quad) in sides {
            if width <= 0.0 || colour.a == 0 {
                continue;
            }
            let Ok(mask) = self.polygon_geometry(&quad) else {
                continue;
            };
            self.push_layer(1.0, Some(mask));
            self.set_brush(colour);
            // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
            // (module docs, "Safety"); the layer pushed above is popped right after
            unsafe {
                self.rt.FillGeometry(&ring, &self.brush, None);
                self.rt.PopLayer();
            }
            self.layer_stack.pop();
        }
    }

    /// The ring between `outer` (rounded by `c`) and `inner` (rounded by
    /// `inner_radii`): two figures, the inner one a hole under the
    /// alternate fill rule. No hole when the border covers the whole box.
    fn ring_geometry(
        &self,
        outer: Rect,
        c: Corners,
        inner: Rect,
        inner_radii: [(f32, f32); 4],
    ) -> Result<ID2D1Geometry> {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the sink is closed before the geometry is used
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            add_rounded_figure(
                &sink,
                outer,
                [(c.tl, c.tl), (c.tr, c.tr), (c.br, c.br), (c.bl, c.bl)],
            );
            if inner.w > 0.0 && inner.h > 0.0 {
                add_rounded_figure(&sink, inner, inner_radii);
            }
            sink.Close()?;
            Ok(path.into())
        }
    }

    /// A closed polygon through `points`.
    fn polygon_geometry(&self, points: &[(f32, f32)]) -> Result<ID2D1Geometry> {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety"); the sink is closed before the geometry is used
        unsafe {
            let path = self.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(point2(points[0].0, points[0].1), D2D1_FIGURE_BEGIN_FILLED);
            for &(x, y) in &points[1..] {
                sink.AddLine(point2(x, y));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            Ok(path.into())
        }
    }

    /// A geometry for the rounded rectangle `rect` with per-corner radii - the
    /// fast `RoundedRectangleGeometry` primitive when the corners are uniform, a
    /// closed line/arc path otherwise.
    fn rounded_geometry(&self, rect: Rect, c: Corners) -> ID2D1Geometry {
        // SAFETY: D2D/DWrite call on this renderer's own objects, arguments live for the call
        // (module docs, "Safety")
        unsafe {
            if uniform_corners(c) {
                let g = self
                    .factory
                    .CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                        rect: rectf(rect),
                        radiusX: c.tl,
                        radiusY: c.tl,
                    })
                    .expect("CreateRoundedRectangleGeometry");
                return g.into();
            }
            let path = self
                .factory
                .CreatePathGeometry()
                .expect("CreatePathGeometry");
            let sink = path.Open().expect("PathGeometry::Open");
            add_rounded_figure(
                &sink,
                rect,
                [(c.tl, c.tl), (c.tr, c.tr), (c.br, c.br), (c.bl, c.bl)],
            );
            sink.Close().expect("GeometrySink::Close");
            path.into()
        }
    }
}

/// Real, off-screen Direct2D rendering - the actual `Canvas` impl that
/// ships, not a `RecordingCanvas` stand-in. A `RecordingCanvas`-based test
/// proves the right `DrawCmd`s were *emitted*; it never touches a live D2D
/// device, so it can't catch what only one can: `CreateBitmap` rejecting a
/// pixel format, or a clip that doesn't mask what it's supposed to - both
/// shipped once, invisible to every other test, and needed a screenshot to
/// find (see ADR-0042/-0043's premultiplied-alpha and rounded-clip fixes).
/// These read the actual rendered pixels back instead.
#[cfg(test)]
mod tests;

#[cfg(test)]
mod frame_timing;
/// SV-33 timing (ADR-0152): `cargo test -p rwg-win --release --lib --
/// --ignored glyph_replay_timing --nocapture`. Replays a display list of
/// real DirectWrite glyph runs - UI labels, long log lines, CJK, emoji -
/// into an off-screen target and prints the time per replay.
#[cfg(test)]
mod glyph_timing;
