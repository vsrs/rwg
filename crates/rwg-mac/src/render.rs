//! The CoreGraphics `Canvas` (ADR-0241): a window's display list drawn into
//! a bitmap of its own, in physical px, kept between frames.
//!
//! - **Retained.** A frame with damage redraws only that rect (clipped);
//!   every other pixel stays from the frames before, as with Direct2D's
//!   retained target on Windows (ADR-0028). The view shows the bitmap as
//!   its layer's contents ([`Renderer::image`]).
//! - **Top-left origin, DIP.** The bitmap's own space is y-up in px; the
//!   base transform flips it and scales by the backing scale, so the
//!   display list's coordinates go in as they are.
//! - **sRGB.** Colours are given in sRGB and the bitmap is sRGB, so a
//!   page has the same colours as on Windows.
//! - **Off-screen.** Nothing here needs a window: the tests draw and read
//!   pixels back, as `rwg-win`'s render tests do.

use std::collections::HashMap;
use std::sync::Arc;

use objc2_core_foundation::{
    CFAttributedString, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGAffineTransform,
    CGFloat, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGBitmapInfo, CGColor,
    CGColorRenderingIntent, CGColorSpace, CGContext, CGDataProvider, CGGradient,
    CGGradientDrawingOptions, CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
    CGInterpolationQuality, CGLineCap, CGLineJoin, kCGColorSpaceSRGB,
};
use objc2_core_text::{
    CTFont, CTLine, kCTFontAttributeName, kCTForegroundColorFromContextAttributeName,
};
use rwg_geom::{Affine, Point, Rect, Size};
use rwg_gfx::{
    BorderSpec, Canvas, Corners, DecorationLine, DisplayList, FillRule, GlyphRun, Gradient,
    ImageHandle, LineCap, LineJoin, LineStyle, Path, PathEl, Stroke, TextRun,
};
use rwg_value::Color;

/// What a `push_*` saved, for its `pop_*`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Frame {
    /// a clip or a transform: one saved graphics state
    State,
    /// an opacity: a transparency layer inside a saved state
    Layer,
}

/// A window's (or a test's) drawing surface.
pub(crate) struct Renderer {
    ctx: CFRetained<CGContext>,
    /// sRGB: what colours, gradients and images are given in
    space: CFRetained<CGColorSpace>,
    /// the bitmap's own: the display's for a window, so Core Animation
    /// shows a frame without converting it (ADR-0250)
    target: CFRetained<CGColorSpace>,
    /// in DIP
    size: Size,
    /// physical px per DIP (the backing scale)
    scale: f32,
    px: (usize, usize),
    frames: Vec<Frame>,
    /// Native uploads retained per render target (ADR-0334).
    images: rwg_gfx::ImageUploads<CFRetained<CGImage>>,
    /// `draw_text`'s fonts, by family, size, weight and slant
    fonts: HashMap<(Arc<str>, u32, u16, bool), CFRetained<CTFont>>,
    /// the opacity groups' bounds for the list being drawn, in order
    /// (ADR-0250), and the next one's index
    layers: Vec<bounds::Layer>,
    next_layer: usize,
}

/// Far outside any page: the outer edge of a clip that keeps the inside of
/// a shape out.
const FAR: f64 = 1.0e6;

/// The cubic Bezier handle length for a quarter ellipse, as a fraction of
/// its radius.
const KAPPA: f64 = 0.552_284_75;

fn cg_rect(r: Rect) -> CGRect {
    CGRect::new(
        CGPoint::new(r.x as CGFloat, r.y as CGFloat),
        CGSize::new(r.w as CGFloat, r.h as CGFloat),
    )
}

fn rgba(c: Color) -> [CGFloat; 4] {
    [
        c.r as CGFloat / 255.0,
        c.g as CGFloat / 255.0,
        c.b as CGFloat / 255.0,
        c.a as CGFloat / 255.0,
    ]
}

/// A rounded rect's radii as `(rx, ry)` per corner: tl, tr, br, bl.
fn radii(c: Corners) -> [(f32, f32); 4] {
    [(c.tl, c.tl), (c.tr, c.tr), (c.br, c.br), (c.bl, c.bl)]
}

/// The inner edge of a border: `outer` less the widths, each corner's
/// radius less the widths of the two sides meeting there - elliptical when
/// they differ, square once the border is thicker than the radius (CSS).
fn inner_border(outer: Rect, c: Corners, w: rwg_geom::Edges) -> (Rect, [(f32, f32); 4]) {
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

/// CSS's `linear-gradient()` line: through the box's centre at `angle_deg`
/// (0 = up, clockwise), long enough that its ends project onto the box's
/// opposite corners.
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

/// rwg's affine (`x' = a x + b y + tx`) as CoreGraphics' (`x' = a x + c y +
/// tx`).
fn cg_affine(m: Affine) -> CGAffineTransform {
    CGAffineTransform {
        a: m.a as CGFloat,
        b: m.c as CGFloat,
        c: m.b as CGFloat,
        d: m.d as CGFloat,
        tx: m.tx as CGFloat,
        ty: m.ty as CGFloat,
    }
}

impl Renderer {
    /// A surface of `size` DIP at `scale` physical px per DIP, sRGB; `None`
    /// when CoreGraphics can't make the bitmap.
    pub(crate) fn new(size: Size, scale: f32) -> Option<Renderer> {
        Self::new_in(size, scale, None)
    }

    /// As [`new`](Self::new), the bitmap in `target` (sRGB without one):
    /// the display's, for a window. Colours stay sRGB, converted as they're
    /// drawn.
    pub(crate) fn new_in(
        size: Size,
        scale: f32,
        target: Option<CFRetained<CGColorSpace>>,
    ) -> Option<Renderer> {
        let space = CGColorSpace::with_name(Some(
            // SAFETY: a constant CoreGraphics exports
            unsafe { kCGColorSpaceSRGB },
        ))?;
        let target = target.unwrap_or_else(|| space.clone());
        let scale = scale.max(0.01);
        let (ctx, px) = Self::bitmap(&target, &space, size, scale)?;
        Some(Renderer {
            ctx,
            space,
            target,
            size,
            scale,
            px,
            frames: Vec::new(),
            images: Default::default(),
            fonts: HashMap::new(),
            layers: Vec::new(),
            next_layer: 0,
        })
    }

    /// A premultiplied BGRA bitmap in `target` for `size` DIP at `scale`,
    /// set up to take DIP with a top-left origin and colours in `colours`.
    fn bitmap(
        target: &CGColorSpace,
        colours: &CGColorSpace,
        size: Size,
        scale: f32,
    ) -> Option<(CFRetained<CGContext>, (usize, usize))> {
        let w = ((size.w * scale).ceil() as usize).max(1);
        let h = ((size.h * scale).ceil() as usize).max(1);
        let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
        // SAFETY: a null data pointer has CoreGraphics allocate (and own)
        // the pixels; a zero row size has it pick one
        let ctx =
            unsafe { CGBitmapContextCreate(std::ptr::null_mut(), w, h, 8, 0, Some(target), info) }?;
        let c = Some(&*ctx);
        // DIP, top-left origin: the bitmap's y-up px space flipped and scaled
        CGContext::translate_ctm(c, 0.0, h as CGFloat);
        CGContext::scale_ctm(c, scale as CGFloat, -scale as CGFloat);
        CGContext::set_fill_color_space(c, Some(colours));
        CGContext::set_stroke_color_space(c, Some(colours));
        CGContext::set_interpolation_quality(c, CGInterpolationQuality::High);
        Some((ctx, (w, h)))
    }

    /// The surface's size in DIP.
    pub(crate) fn size(&self) -> Size {
        self.size
    }

    /// Resize to `size` DIP at `scale`: a new bitmap, drawn whole by the
    /// next [`render`](Self::render). `false` if it couldn't be made (the
    /// old one stays).
    pub(crate) fn resize(&mut self, size: Size, scale: f32) -> bool {
        let scale = scale.max(0.01);
        let w = ((size.w * scale).ceil() as usize).max(1);
        let h = ((size.h * scale).ceil() as usize).max(1);
        if (w, h) == self.px && scale == self.scale {
            self.size = size;
            return true;
        }
        let Some((ctx, px)) = Self::bitmap(&self.target, &self.space, size, scale) else {
            return false;
        };
        self.ctx = ctx;
        self.px = px;
        self.size = size;
        self.scale = scale;
        true
    }

    /// Draw `list` over `clear` (the page's background), all of it or only
    /// inside `clip` (DIP); pixels outside `clip` keep the previous frame's.
    /// `punch` (a rect, and the span key of the content to keep there) is
    /// then made transparent whatever the clip, its content drawn again
    /// without its fills: a `type=system` title bar, where the system's
    /// material shows through (ADR-0247), as on Windows (ADR-0058).
    pub(crate) fn render(
        &mut self,
        clear: Color,
        list: &DisplayList,
        clip: Option<Rect>,
        punch: Option<(Rect, Option<u64>)>,
    ) {
        let c = Some(&*self.ctx);
        let whole = Rect::new(0.0, 0.0, self.size.w, self.size.h);
        // on whole device pixels: an edge through a pixel would blend the
        // new frame into the old one there (ADR-0259)
        let s = self.scale;
        let area = clip
            .map(|r| {
                Rect::from_ltrb(
                    (r.x * s).floor() / s,
                    (r.y * s).floor() / s,
                    (r.right() * s).ceil() / s,
                    (r.bottom() * s).ceil() / s,
                )
            })
            .and_then(|r| r.intersection(whole))
            .unwrap_or(whole);
        CGContext::save_g_state(c);
        CGContext::clip_to_rect(c, cg_rect(area));
        // an opaque background covers every pixel itself (ADR-0250)
        if clear.a < 255 {
            CGContext::clear_rect(c, cg_rect(area));
        }
        self.fill_rect(area, clear);
        self.frames.clear();
        // The prepass must see every opacity push, including offscreen ones.
        // On retained lists without groups the block summaries suffice.
        self.layers = if list.has_opacity_groups() {
            bounds::opacity_layers(list.iter())
        } else {
            Vec::new()
        };
        self.next_layer = 0;
        // Keep the device-aligned CGContext clip exact. Only grow the CPU
        // rejection bounds for antialiased edges (ADR-0352).
        if area != whole || list.len() >= 1024 {
            list.replay_clipped(self, area.inflate(rwg_geom::Edges::all(2.0 / s)));
        } else {
            list.replay(self);
        }
        self.unwind();
        CGContext::restore_g_state(Some(&*self.ctx));
        if let Some((hole, keep)) = punch {
            let c = Some(&*self.ctx);
            CGContext::save_g_state(c);
            CGContext::clip_to_rect(c, cg_rect(hole));
            CGContext::clear_rect(c, cg_rect(hole));
            if let Some(span) = keep.and_then(|k| list.spans().iter().find(|s| s.owner == k)) {
                // a range of the list: its groups unbounded
                self.layers.clear();
                list.replay_range_foreground(self, span.start as usize..span.end as usize);
                self.unwind();
            }
            CGContext::restore_g_state(Some(&*self.ctx));
        }
    }

    /// The last list's opacity groups, for `RWG_MAC_DEBUG`: how many, how
    /// many unbounded, the biggest.
    pub(crate) fn layer_report(&self) -> String {
        let unbounded = self.layers.iter().filter(|l| l.bounds.is_none()).count();
        let single = self.layers.iter().filter(|l| l.single).count();
        let biggest = self
            .layers
            .iter()
            .filter(|l| !l.single)
            .filter_map(|l| l.bounds)
            .max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
        format!(
            "{} opacity groups ({single} without a layer, {unbounded} unbounded), biggest layer {biggest:?}",
            self.layers.len()
        )
    }

    /// Close what a list left pushed.
    fn unwind(&mut self) {
        while let Some(f) = self.frames.pop() {
            self.pop(f);
        }
    }

    /// The bitmap as an image, for the view's layer. CoreGraphics copies
    /// the pixels only when the bitmap is drawn into again while the image
    /// lives.
    pub(crate) fn image(&self) -> Option<CFRetained<CGImage>> {
        CGBitmapContextCreateImage(Some(&self.ctx))
    }

    /// The pixel at physical `(x, y)` (top-left origin), as straight RGBA.
    pub(crate) fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        use objc2_core_graphics::{CGBitmapContextGetBytesPerRow, CGBitmapContextGetData};
        assert!(
            x < self.px.0 && y < self.px.1,
            "({x}, {y}) is off the bitmap"
        );
        let data = CGBitmapContextGetData(Some(&self.ctx)) as *const u8;
        let stride = CGBitmapContextGetBytesPerRow(Some(&self.ctx));
        // SAFETY: the bitmap's own pixels, `stride` bytes a row, 4 a pixel;
        // the row and column are checked above. Row 0 is the top: the
        // context's memory is top-down, its y-up space notwithstanding
        let [b, g, r, a] = unsafe {
            let p = data.add(y * stride + x * 4);
            [*p, *p.add(1), *p.add(2), *p.add(3)]
        };
        let un = |v: u8| {
            if a == 0 {
                0
            } else {
                ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8
            }
        };
        [un(r), un(g), un(b), a]
    }

    /// The bitmap's size in physical px.
    pub(crate) fn px(&self) -> (usize, usize) {
        self.px
    }

    fn set_fill(&self, color: Color) {
        let k = rgba(color);
        // SAFETY: four components, the fill colour space's (sRGB) three
        // plus alpha
        unsafe { CGContext::set_fill_color(Some(&self.ctx), k.as_ptr()) };
    }

    /// `path` as the context's current path (ADR-0273). A segment after a
    /// close continues from the closed subpath's start, as in the path.
    fn add_path(&self, path: &Path) {
        let c = Some(&*self.ctx);
        let xy = |p: Point| (p.x as f64, p.y as f64);
        CGContext::begin_path(c);
        for el in path.elements() {
            match *el {
                PathEl::MoveTo(p) => {
                    let (x, y) = xy(p);
                    CGContext::move_to_point(c, x, y);
                }
                PathEl::LineTo(p) => {
                    let (x, y) = xy(p);
                    CGContext::add_line_to_point(c, x, y);
                }
                PathEl::QuadTo(k, p) => {
                    let ((kx, ky), (x, y)) = (xy(k), xy(p));
                    CGContext::add_quad_curve_to_point(c, kx, ky, x, y);
                }
                PathEl::CubicTo(k1, k2, p) => {
                    let ((ax, ay), (bx, by), (x, y)) = (xy(k1), xy(k2), xy(p));
                    CGContext::add_curve_to_point(c, ax, ay, bx, by, x, y);
                }
                PathEl::Close => CGContext::close_path(c),
            }
        }
    }

    fn set_stroke(&self, color: Color) {
        let k = rgba(color);
        // SAFETY: as `set_fill`
        unsafe { CGContext::set_stroke_color(Some(&self.ctx), k.as_ptr()) };
    }

    /// Add a closed rounded rect with per-corner `(rx, ry)` radii (tl, tr,
    /// br, bl) to the current path.
    fn add_rounded(&self, rect: Rect, radii: [(f32, f32); 4]) {
        let c = Some(&*self.ctx);
        let (l, t, r, b) = (
            rect.x as f64,
            rect.y as f64,
            rect.right() as f64,
            rect.bottom() as f64,
        );
        // radii no bigger than the box, as CSS scales them
        let (w, h) = (r - l, b - t);
        let mut k: f64 = 1.0;
        let [tl, tr, br, bl] = radii.map(|(x, y)| (x.max(0.0) as f64, y.max(0.0) as f64));
        for (sum, len) in [
            (tl.0 + tr.0, w),
            (bl.0 + br.0, w),
            (tl.1 + bl.1, h),
            (tr.1 + br.1, h),
        ] {
            if sum > len && sum > 0.0 {
                k = k.min(len / sum);
            }
        }
        let [tl, tr, br, bl] = [tl, tr, br, bl].map(|(x, y)| (x * k, y * k));
        CGContext::move_to_point(c, l + tl.0, t);
        CGContext::add_line_to_point(c, r - tr.0, t);
        CGContext::add_curve_to_point(
            c,
            r - tr.0 + tr.0 * KAPPA,
            t,
            r,
            t + tr.1 - tr.1 * KAPPA,
            r,
            t + tr.1,
        );
        CGContext::add_line_to_point(c, r, b - br.1);
        CGContext::add_curve_to_point(
            c,
            r,
            b - br.1 + br.1 * KAPPA,
            r - br.0 + br.0 * KAPPA,
            b,
            r - br.0,
            b,
        );
        CGContext::add_line_to_point(c, l + bl.0, b);
        CGContext::add_curve_to_point(
            c,
            l + bl.0 - bl.0 * KAPPA,
            b,
            l,
            b - bl.1 + bl.1 * KAPPA,
            l,
            b - bl.1,
        );
        CGContext::add_line_to_point(c, l, t + tl.1);
        CGContext::add_curve_to_point(
            c,
            l,
            t + tl.1 - tl.1 * KAPPA,
            l + tl.0 - tl.0 * KAPPA,
            t,
            l + tl.0,
            t,
        );
        CGContext::close_path(c);
    }

    /// Clip to `rect` rounded by `corners`.
    fn clip_rounded(&self, rect: Rect, corners: Corners) {
        let c = Some(&*self.ctx);
        if corners.is_zero() {
            CGContext::clip_to_rect(c, cg_rect(rect));
        } else {
            CGContext::begin_path(c);
            self.add_rounded(rect, radii(corners));
            CGContext::clip(c);
        }
    }

    /// The `CGImage` for `image`, made once per decoded image.
    fn cg_image(&mut self, image: &ImageHandle) -> Option<CFRetained<CGImage>> {
        if let Some(img) = self.images.get(image) {
            return Some(img.clone());
        }
        let img = decoded_image(&image.0, &self.space)?;
        self.images.insert(image, img.clone());
        Some(img)
    }

    /// `draw_text`'s font for `run`: the family by name, the system UI
    /// font for `system-ui` and for a family that isn't installed; the
    /// weight and slant as traits.
    fn font(&mut self, run: &TextRun) -> CFRetained<CTFont> {
        let key = (
            run.font_family.clone(),
            run.font_size.to_bits(),
            run.font_weight,
            run.italic,
        );
        if let Some(f) = self.fonts.get(&key) {
            return f.clone();
        }
        let size = run.font_size.max(1.0) as CGFloat;
        let font =
            rwg_text::coretext::font_for(&run.font_family, size, run.font_weight, run.italic);
        if self.fonts.len() >= 64 {
            self.fonts.clear();
        }
        self.fonts.insert(key, font.clone());
        font
    }

    fn pop(&mut self, f: Frame) {
        let c = Some(&*self.ctx);
        if f == Frame::Layer {
            CGContext::end_transparency_layer(c);
        }
        CGContext::restore_g_state(c);
    }

    /// The ring between `outer` rounded by `corners` and the border's
    /// inner edge, as the current path (even-odd).
    fn add_ring(&self, outer: Rect, corners: Corners, b: &BorderSpec) {
        let (inner, inner_radii) = inner_border(outer, corners, b.widths);
        CGContext::begin_path(Some(&self.ctx));
        self.add_rounded(outer, radii(corners));
        if inner.w > 0.0 && inner.h > 0.0 {
            self.add_rounded(inner, inner_radii);
        }
    }
}

impl Canvas for Renderer {
    fn size(&self) -> Size {
        self.size
    }

    fn fill_rect(&mut self, rect: Rect, color: Color) {
        if color.a == 0 {
            return;
        }
        self.set_fill(color);
        CGContext::fill_rect(Some(&self.ctx), cg_rect(rect));
    }

    fn fill_round_rect(&mut self, rect: Rect, corners: Corners, color: Color) {
        if color.a == 0 {
            return;
        }
        if corners.is_zero() {
            return self.fill_rect(rect, color);
        }
        self.set_fill(color);
        CGContext::begin_path(Some(&self.ctx));
        self.add_rounded(rect, radii(corners));
        CGContext::fill_path(Some(&self.ctx));
    }

    fn fill_gradient(&mut self, rect: Rect, corners: Corners, gradient: &Gradient) {
        let stops = match gradient {
            Gradient::Linear { stops, .. } => stops,
            Gradient::Radial(r) => &r.stops,
        };
        if stops.len() < 2 || rect.w <= 0.0 || rect.h <= 0.0 {
            return;
        }
        let mut components = Vec::with_capacity(stops.len() * 4);
        let mut locations = Vec::with_capacity(stops.len());
        let mut last = 0.0f64;
        for s in stops {
            components.extend_from_slice(&rgba(s.color));
            // CoreGraphics wants them in order, in 0..=1
            last = (s.offset as f64).clamp(last, 1.0);
            locations.push(last);
        }
        // SAFETY: four components per location, `stops.len()` of each
        let Some(g) = (unsafe {
            CGGradient::with_color_components(
                Some(&self.space),
                components.as_ptr(),
                locations.as_ptr(),
                locations.len(),
            )
        }) else {
            return;
        };
        // past the first / last stop, that stop's colour (CSS)
        let extend = CGGradientDrawingOptions::DrawsBeforeStartLocation
            | CGGradientDrawingOptions::DrawsAfterEndLocation;
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        self.clip_rounded(rect, corners);
        match gradient {
            Gradient::Linear {
                angle_deg, corner, ..
            } => {
                let angle = Gradient::linear_angle(*angle_deg, *corner, rect);
                let (p0, p1) = linear_gradient_line(rect, angle);
                CGContext::draw_linear_gradient(
                    c,
                    Some(&g),
                    CGPoint::new(p0.x as f64, p0.y as f64),
                    CGPoint::new(p1.x as f64, p1.y as f64),
                    extend,
                );
            }
            Gradient::Radial(r) => {
                // an ellipse is a circle scaled along y (ADR-0234)
                let (centre, rx, ry) = r.geometry(rect);
                if rx > 0.0 && ry > 0.0 {
                    CGContext::translate_ctm(c, centre.x as f64, centre.y as f64);
                    CGContext::scale_ctm(c, 1.0, (ry / rx) as f64);
                    let o = CGPoint::new(0.0, 0.0);
                    CGContext::draw_radial_gradient(c, Some(&g), o, 0.0, o, rx as f64, extend);
                } else {
                    // a zero-size gradient is its last colour
                    if let Some(s) = stops.last() {
                        self.set_fill(s.color);
                        CGContext::fill_rect(c, cg_rect(rect));
                    }
                }
            }
        }
        CGContext::restore_g_state(c);
    }

    fn stroke_border(&mut self, outer: Rect, corners: Corners, b: &BorderSpec) {
        if rwg_gfx::paint_styled_border(self, outer, corners, b) {
            return;
        }
        let w = b.widths;
        if corners.is_zero() {
            // square corners: four bands, top and bottom full width
            if w.top > 0.0 {
                self.fill_rect(Rect::new(outer.x, outer.y, outer.w, w.top), b.color_top);
            }
            if w.bottom > 0.0 {
                self.fill_rect(
                    Rect::new(outer.x, outer.bottom() - w.bottom, outer.w, w.bottom),
                    b.color_bottom,
                );
            }
            let mid = outer.h - w.top - w.bottom;
            if w.left > 0.0 && mid > 0.0 {
                self.fill_rect(
                    Rect::new(outer.x, outer.y + w.top, w.left, mid),
                    b.color_left,
                );
            }
            if w.right > 0.0 && mid > 0.0 {
                self.fill_rect(
                    Rect::new(outer.right() - w.right, outer.y + w.top, w.right, mid),
                    b.color_right,
                );
            }
            return;
        }
        let c = Some(&*self.ctx);
        let colours = [b.color_top, b.color_right, b.color_bottom, b.color_left];
        if colours.iter().all(|&k| k == b.color_top) {
            if b.color_top.a > 0 {
                self.set_fill(b.color_top);
                self.add_ring(outer, corners, b);
                CGContext::eo_fill_path(c);
            }
            return;
        }
        // a colour per side: the ring, masked to each side's trapezoid
        // between the outer and inner corners, as browsers split it. The
        // trapezoids reach a point past both edges along their corners'
        // diagonals: the ring's own fill makes the edges, the mask only
        // splits the corners (a mask exactly a hairline wide, on a
        // fractional pixel, left a side's edge at a quarter of its colour)
        let (l, t, r, bt) = (outer.x, outer.y, outer.right(), outer.bottom());
        let (il, it, ir, ib) = (l + w.left, t + w.top, r - w.right, bt - w.bottom);
        let reach = |o: (f32, f32), i: (f32, f32)| {
            let (dx, dy) = (i.0 - o.0, i.1 - o.1);
            let len = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
            let (ux, uy) = (dx / len, dy / len);
            ((o.0 - ux, o.1 - uy), (i.0 + ux, i.1 + uy))
        };
        let (tl, itl) = reach((l, t), (il, it));
        let (tr, itr) = reach((r, t), (ir, it));
        let (br, ibr) = reach((r, bt), (ir, ib));
        let (bl, ibl) = reach((l, bt), (il, ib));
        let sides = [
            (w.top, b.color_top, [tl, tr, itr, itl]),
            (w.right, b.color_right, [tr, br, ibr, itr]),
            (w.bottom, b.color_bottom, [br, bl, ibl, ibr]),
            (w.left, b.color_left, [bl, tl, itl, ibl]),
        ];
        for (width, colour, quad) in sides {
            if width <= 0.0 || colour.a == 0 {
                continue;
            }
            CGContext::save_g_state(c);
            CGContext::begin_path(c);
            CGContext::move_to_point(c, quad[0].0 as f64, quad[0].1 as f64);
            for &(x, y) in &quad[1..] {
                CGContext::add_line_to_point(c, x as f64, y as f64);
            }
            CGContext::close_path(c);
            CGContext::clip(c);
            self.set_fill(colour);
            self.add_ring(outer, corners, b);
            CGContext::eo_fill_path(c);
            CGContext::restore_g_state(c);
        }
    }

    fn fill_path(&mut self, path: &Path, rule: FillRule, color: Color) {
        if color.a == 0 || path.is_empty() {
            return;
        }
        self.set_fill(color);
        self.add_path(path);
        match rule {
            FillRule::NonZero => CGContext::fill_path(Some(&self.ctx)),
            FillRule::EvenOdd => CGContext::eo_fill_path(Some(&self.ctx)),
        }
    }

    fn stroke_path(&mut self, path: &Path, stroke: &Stroke, color: Color) {
        if color.a == 0 || path.is_empty() || stroke.width.is_nan() || stroke.width <= 0.0 {
            return;
        }
        let c = Some(&*self.ctx);
        self.set_stroke(color);
        CGContext::save_g_state(c);
        CGContext::set_line_width(c, stroke.width as f64);
        CGContext::set_line_cap(
            c,
            match stroke.cap {
                LineCap::Butt => CGLineCap::Butt,
                LineCap::Round => CGLineCap::Round,
                LineCap::Square => CGLineCap::Square,
            },
        );
        // CoreGraphics' miter turns to a bevel past the limit, as SVG's
        CGContext::set_line_join(
            c,
            match stroke.join {
                LineJoin::Miter => CGLineJoin::Miter,
                LineJoin::Round => CGLineJoin::Round,
                LineJoin::Bevel => CGLineJoin::Bevel,
            },
        );
        CGContext::set_miter_limit(c, stroke.miter_limit as f64);
        self.add_path(path);
        CGContext::stroke_path(c);
        CGContext::restore_g_state(c);
    }

    fn box_shadow(
        &mut self,
        rect: Rect,
        corners: Corners,
        color: Color,
        offset: Point,
        blur: f32,
        spread: f32,
        inset: bool,
    ) {
        if inset || color.a == 0 {
            return; // outset only, as on Windows
        }
        let shape = rect.inflate(rwg_geom::Edges::all(spread));
        if shape.w <= 0.0 || shape.h <= 0.0 {
            return;
        }
        let grown = Corners {
            tl: (corners.tl + spread).max(0.0),
            tr: (corners.tr + spread).max(0.0),
            br: (corners.br + spread).max(0.0),
            bl: (corners.bl + spread).max(0.0),
        };
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        // an outer shadow isn't drawn under its box (CSS): clip the box out
        CGContext::begin_path(c);
        CGContext::add_rect(
            c,
            CGRect::new(CGPoint::new(-FAR, -FAR), CGSize::new(2.0 * FAR, 2.0 * FAR)),
        );
        self.add_rounded(rect, radii(corners));
        CGContext::eo_clip(c);
        // The shape is filled far to the left and its shadow cast back to
        // where it belongs: only the shadow lands on the page. A shadow's
        // offset and blur are in device space, the transform's scale and
        // flip not applied: converted here.
        let away = (shape.right() + blur * 3.0 + offset.x.abs() + 64.0) as f64 + shape.w as f64;
        let back = CGContext::convert_size_to_device_space(c, CGSize::new(away, 0.0));
        let off = CGContext::convert_size_to_device_space(
            c,
            CGSize::new(offset.x as f64, offset.y as f64),
        );
        let unit = CGContext::convert_size_to_device_space(c, CGSize::new(1.0, 1.0));
        let dev_scale = (unit.width.abs() * unit.height.abs()).sqrt();
        let k = rgba(color);
        let shadow = CGColor::new_srgb(k[0], k[1], k[2], k[3]);
        // its y measured the other way from the device's, as found by
        // drawing one (`a_box_shadow_falls_outside_the_box_and_not_under_it`)
        CGContext::set_shadow_with_color(
            c,
            CGSize::new(back.width + off.width, -(back.height + off.height)),
            blur.max(0.0) as f64 * dev_scale,
            Some(&shadow),
        );
        self.set_fill(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        });
        CGContext::begin_path(c);
        let far = Rect::new(shape.x - away as f32, shape.y, shape.w, shape.h);
        self.add_rounded(far, radii(grown));
        CGContext::fill_path(c);
        CGContext::restore_g_state(c);
    }

    fn draw_text(&mut self, origin: Point, run: &TextRun) {
        if run.text.is_empty() || run.color.a == 0 {
            return;
        }
        let font = self.font(run);
        let c = &*self.ctx;
        self.set_fill(run.color);
        let text = CFString::from_str(&run.text);
        // SAFETY: CoreText constants; a dictionary of a font and a boolean
        let line = unsafe {
            let keys: [&CFString; 2] = [
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            ];
            let values: [&CFType; 2] = [font.as_ref(), CFBoolean::new(true).as_ref()];
            let attrs = CFDictionary::from_slices(&keys, &values);
            let Some(s) = CFAttributedString::new(None, Some(&text), Some(attrs.as_opaque()))
            else {
                return;
            };
            CTLine::with_attributed_string(&s)
        };
        // the run's top-left corner; the line's baseline under it
        // SAFETY: a live font
        let ascent = unsafe { font.ascent() };
        let x = origin.x as f64
            + match run.align {
                1 | 2 => {
                    let w = run.wrap_width.unwrap_or(0.0) as f64;
                    // SAFETY: a live line
                    let lw = unsafe {
                        line.typographic_bounds(
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        )
                    };
                    let room = (w - lw).max(0.0);
                    if run.align == 1 { room / 2.0 } else { room }
                }
                _ => 0.0,
            };
        CGContext::save_g_state(Some(c));
        // glyphs upright in the flipped space
        CGContext::set_text_matrix(
            Some(c),
            CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: -1.0,
                tx: 0.0,
                ty: 0.0,
            },
        );
        CGContext::set_text_position(Some(c), x, origin.y as f64 + ascent);
        // SAFETY: a live line and context
        unsafe { line.draw(c) };
        CGContext::restore_g_state(Some(c));
    }

    fn replay_cache_key(&self) -> Option<std::any::TypeId> {
        Some(std::any::TypeId::of::<Self>())
    }

    fn glyph_bounds(&self, origin: Point, runs: &[GlyphRun]) -> Option<Rect> {
        crate::text::glyph_bounds(origin, runs)
    }

    fn draw_glyphs(&mut self, origin: Point, runs: &[GlyphRun], color: Color) {
        crate::text::draw_glyphs(&self.ctx, origin, runs, color, |c| self.set_fill(c));
    }

    fn draw_decoration_line(&mut self, line: DecorationLine) {
        if line.color.a == 0 || line.thickness <= 0.0 {
            return;
        }
        let c = Some(&*self.ctx);
        let (p0, p1, t) = (line.p0, line.p1, line.thickness as f64);
        self.set_stroke(line.color);
        CGContext::save_g_state(c);
        CGContext::set_line_width(c, t);
        let segment = |dy: f64, width: f64| {
            CGContext::set_line_width(c, width);
            CGContext::begin_path(c);
            CGContext::move_to_point(c, p0.x as f64, p0.y as f64 + dy);
            CGContext::add_line_to_point(c, p1.x as f64, p1.y as f64 + dy);
            CGContext::stroke_path(c);
        };
        match line.style {
            LineStyle::Solid => segment(0.0, t),
            LineStyle::Dotted | LineStyle::Dashed => {
                // as Direct2D's: dots round, a stroke's width apart; dashes
                // twice its width, with gaps as long
                let (cap, lengths) = if line.style == LineStyle::Dotted {
                    (CGLineCap::Round, [0.0, 2.0 * t])
                } else {
                    (CGLineCap::Butt, [2.0 * t, 2.0 * t])
                };
                CGContext::set_line_cap(c, cap);
                // SAFETY: two lengths
                unsafe { CGContext::set_line_dash(c, 0.0, lengths.as_ptr(), 2) };
                segment(0.0, t);
            }
            LineStyle::Double => {
                // two strokes a third as thick, as far apart
                let each = (t / 3.0).max(1.0);
                segment(-each, each);
                segment(each, each);
            }
            LineStyle::Wavy => {
                let amplitude = line.wave_amplitude.unwrap_or(line.thickness * 0.9).max(0.5) as f64;
                let half = line
                    .wave_wavelength
                    .map_or(line.thickness * 2.5, |wl| wl / 2.0)
                    .max(1.0) as f64;
                let (x0, y0) = (p0.x as f64, p0.y as f64);
                let dx = p1.x as f64 - x0;
                let (len, dir) = (dx.abs(), dx.signum());
                CGContext::begin_path(c);
                CGContext::move_to_point(c, x0, y0);
                let (mut x, mut up) = (0.0f64, true);
                while x < len {
                    let seg = half.min(len - x);
                    let peak = if up { -amplitude } else { amplitude };
                    CGContext::add_quad_curve_to_point(
                        c,
                        x0 + dir * (x + seg * 0.5),
                        y0 + peak,
                        x0 + dir * (x + seg),
                        y0,
                    );
                    x += seg;
                    up = !up;
                }
                CGContext::stroke_path(c);
            }
        }
        CGContext::restore_g_state(c);
    }

    fn draw_image(&mut self, dst: Rect, image: ImageHandle, opacity: f32, tile: bool) {
        if dst.w <= 0.0 || dst.h <= 0.0 || opacity <= 0.0 {
            return;
        }
        let Some(img) = self.cg_image(&image) else {
            return;
        };
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        CGContext::clip_to_rect(c, cg_rect(dst));
        CGContext::set_alpha(c, opacity.min(1.0) as f64);
        // an image draws upright in a y-up space: flipped back for it, its
        // top-left corner at the origin
        CGContext::translate_ctm(c, dst.x as f64, dst.y as f64);
        CGContext::scale_ctm(c, 1.0, -1.0);
        if tile {
            // native size, repeated from the box's corner (ADR-0042)
            let (w, h) = (image.0.width as f64, image.0.height as f64);
            let r = CGRect::new(CGPoint::new(0.0, -h), CGSize::new(w, h));
            CGContext::draw_tiled_image(c, r, Some(&img));
        } else {
            // stretched to the box (`object-fit: fill`)
            let r = CGRect::new(
                CGPoint::new(0.0, -dst.h as f64),
                CGSize::new(dst.w as f64, dst.h as f64),
            );
            CGContext::draw_image(c, r, Some(&img));
        }
        CGContext::restore_g_state(c);
    }

    fn material(&mut self, rect: Rect, corners: Corners, _names: &str) {
        // what's under the box, cleared for the window's material views
        // below the page to show (ADR-0271); which material is the
        // host's, from the list (`DisplayList::materials`)
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        self.clip_rounded(rect, corners);
        CGContext::clear_rect(c, cg_rect(rect));
        CGContext::restore_g_state(c);
    }

    fn push_clip_rect(&mut self, rect: Rect, corners: Corners) {
        CGContext::save_g_state(Some(&self.ctx));
        self.clip_rounded(rect, corners);
        self.frames.push(Frame::State);
    }

    fn pop_clip(&mut self) {
        if let Some(f) = self.frames.pop() {
            self.pop(f);
        }
    }

    fn push_opacity(&mut self, opacity: f32) {
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        CGContext::set_alpha(c, opacity.clamp(0.0, 1.0) as f64);
        let layer = self.layers.get(self.next_layer).copied();
        self.next_layer += 1;
        // one drawing: drawn with the alpha, no layer (ADR-0250)
        if layer.is_some_and(|l| l.single) {
            self.frames.push(Frame::State);
            return;
        }
        // the layer as big as what the group draws, a px more for
        // antialiased edges; unbounded when that isn't known
        // SAFETY: no auxiliary dictionary
        unsafe {
            match layer.and_then(|l| l.bounds) {
                Some(r) => CGContext::begin_transparency_layer_with_rect(
                    c,
                    cg_rect(r.inflate(rwg_geom::Edges::all(1.0))),
                    None,
                ),
                None => CGContext::begin_transparency_layer(c, None),
            }
        }
        self.frames.push(Frame::Layer);
    }

    fn pop_opacity(&mut self) {
        if let Some(f) = self.frames.pop() {
            self.pop(f);
        }
    }

    fn push_transform(&mut self, m: Affine) {
        let c = Some(&*self.ctx);
        CGContext::save_g_state(c);
        CGContext::concat_ctm(c, cg_affine(m));
        self.frames.push(Frame::State);
    }

    fn pop_transform(&mut self) {
        if let Some(f) = self.frames.pop() {
            self.pop(f);
        }
    }
}

#[cfg(feature = "system-drag-drop")]
pub(crate) fn bitmap_image(d: &rwg_gfx::DecodedImage) -> Option<CFRetained<CGImage>> {
    // SAFETY: the exported sRGB color space name.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    decoded_image(d, &space)
}

fn decoded_image(d: &rwg_gfx::DecodedImage, space: &CGColorSpace) -> Option<CFRetained<CGImage>> {
    let (w, h) = (d.width as usize, d.height as usize);
    if w == 0 || h == 0 || d.rgba.len() < w * h * 4 {
        return None;
    }
    let data = objc2_core_foundation::CFData::from_bytes(&d.rgba[..w * h * 4]);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    // straight-alpha RGBA, as `DecodedImage` holds it
    let info = CGBitmapInfo(CGImageAlphaInfo::Last.0 | CGImageByteOrderInfo::OrderDefault.0);
    // SAFETY: `w * h * 4` bytes in the provider, a null decode array
    let img = unsafe {
        CGImage::new(
            w,
            h,
            8,
            32,
            w * 4,
            Some(space),
            info,
            Some(&provider),
            std::ptr::null(),
            true,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }?;
    Some(img)
}

mod bounds;

#[cfg(test)]
mod tests;
