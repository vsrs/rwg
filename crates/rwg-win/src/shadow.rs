//! CPU-rasterised, gaussian-blurred **alpha mask** for `box-shadow`.
//!
//! # Why this exists
//!
//! The D2D 1.0 backend ([`crate::render`]) draws into an `ID2D1HwndRenderTarget`,
//! which has no `ID2D1Effect` - the built-in gaussian-blur / shadow effects need
//! an `ID2D1DeviceContext` (D2D 1.1), i.e. the DirectComposition upgrade. So a
//! real gaussian blur is computed here, on the CPU, over an 8-bit coverage
//! buffer. [`crate::render::Renderer::box_shadow`] uploads the buffer as an A8
//! `ID2D1Bitmap` and paints it with `FillOpacityMask` (a solid shadow-colour
//! brush, masked by this coverage), caching the bitmap by shape so a list of
//! identical boxes only blurs once.
//!
//! # Units and resolution
//!
//! `box-shadow` is specified in CSS px (device-independent pixels, DIPs), but a
//! HiDPI render target has more than one physical pixel per DIP. If the mask
//! were rasterised at 1 sample per DIP, D2D would have to **bilinearly upscale**
//! it to physical pixels at blit time - visibly softening the rounded-corner
//! arcs and turning a hard (`blur: 0`) shadow edge into a one-pixel ramp.
//!
//! To avoid that, [`shadow_mask`] takes a `scale` (physical pixels per DIP, =
//! the render target's `dpi_scale`) and does **all** of its geometry in physical
//! pixels: the box is `w*scale x h*scale`, the corner radii are `r*scale`, the
//! blur's standard deviation is `blur*scale / 2`, and the padding is the kernel
//! radius in physical pixels. The caller then creates the `ID2D1Bitmap` at
//! `96*scale` DPI so one texel maps to exactly one physical pixel - no scaling
//! in D2D, so the mask is as crisp as the display allows.
//!
//! Consequences: [`ShadowMask::w`] / [`ShadowMask::h`] / [`ShadowMask::pad`] are
//! **physical-pixel** counts, and the mask's memory cost grows with `scale^2`
//! (2.25x at 150 %, 4x at 200 %). The full-size fallback guard uses physical
//! pixels, and cache keys include DPI scale so masks are not reused at the
//! wrong resolution.
//!
//! # CSS semantics handled here
//!
//! * `blur` is `2*sigma` - the CSS blur radius is twice the gaussian standard
//!   deviation. `blur: 0` skips the blur entirely (a crisp, offset shape).
//! * `spread` and `offset` are **not** applied here: the caller inflates the
//!   shape by `spread` (growing the radii with it) before calling, and shifts
//!   the blit by `offset`.
//! * Inset shadows are out of scope (outset only, v1).
//!
//! # Cached tiles and fallback masks
//!
//! For uniform corner radii and a sufficiently large box, the caller uses
//! [`nine_slice_tile`]: four corners are drawn 1:1, while the edges and centre
//! stretch to the box. The cached tile depends on radius, blur and DPI scale,
//! not box width or height, so resizing can reuse it.
//!
//! Different corner radii or a box too small for 9-slicing use a full-size
//! [`shadow_mask`]. The caller quantizes its box dimensions to an 8-DIP grid
//! for cache reuse. If this fallback mask, including blur padding, would
//! exceed 4,000,000 physical pixels, it uses a cheap stacked-rect
//! approximation instead. This size guard applies to the full-size fallback,
//! not to the 9-slice tile path. Mask upload failure also uses the approximation.

/// A gaussian-blurred rounded-rect coverage mask, ready to upload as an A8
/// bitmap.
///
/// All three size fields are **physical-pixel** counts (see the module docs):
/// the buffer is authored at the render target's resolution so D2D can blit it
/// 1 texel : 1 pixel.
pub struct ShadowMask {
    /// buffer width, physical px
    pub w: usize,
    /// buffer height, physical px
    pub h: usize,
    /// transparent margin (physical px) baked around the shape box on every
    /// side - equal to the blur's reach. The caller positions the blit so the
    /// shape box lands where it belongs, i.e. it offsets the destination by
    /// `-pad` (converted back to DIPs).
    pub pad: usize,
    /// `w - h` coverage bytes, row-major, no row padding, `0` = fully outside
    /// the shadow, `255` = fully inside.
    pub a8: Vec<u8>,
}

/// The blur's visible reach - and the separable-kernel radius - in **physical
/// pixels**, for a CSS `blur` radius (DIPs) at render-target `scale` (physical
/// px per DIP).
///
/// A gaussian is truncated at 3sigma (it carries ~99.7 % of the mass there); with
/// `sigma = blur/2` that is `1.5*blur` DIPs, or `1.5*blur*scale` physical px,
/// rounded up and clamped to at least 1 so there is always a transparent
/// border to blit into.
///
/// The caller uses this to size the mask (and decide the stacked-rect
/// fallback) before paying for a full rasterise.
pub fn reach_px(blur: f32, scale: f32) -> usize {
    ((blur.max(0.0) * 1.5 * scale.max(0.01)).ceil() as usize).max(1)
}

/// Rasterise and blur the alpha mask for a `w`x`h` rounded rect.
///
/// * `w`, `h` - the shadow shape's size in **DIPs** (already grown by `spread`).
/// * `corners` - border radii `[top-left, top-right, bottom-right, bottom-left]`
///   in **DIPs** (already grown by `spread`); each is clamped to the shape's
///   half-extents per quadrant.
/// * `blur` - the CSS blur radius in **DIPs** (`sigma = blur/2`); `0` -> no blur.
/// * `scale` - physical pixels per DIP (the render target's `dpi_scale`); every
///   length above is multiplied by this so the buffer is authored at physical
///   resolution.
///
/// The returned buffer is padded by [`reach_px`] on all four sides, so a blit
/// at `shape_origin - pad` places the shape box correctly and leaves room for
/// the blur to fall off into transparency.
pub fn shadow_mask(w: f32, h: f32, corners: [f32; 4], blur: f32, scale: f32) -> ShadowMask {
    let scale = scale.max(0.01);
    // everything from here on is in physical pixels
    let pad = reach_px(blur, scale);
    let bw = (w * scale).ceil().max(1.0) as usize;
    let bh = (h * scale).ceil().max(1.0) as usize;
    let mw = bw + 2 * pad;
    let mh = bh + 2 * pad;

    let sw = w * scale; // shape extent, physical px
    let sh = h * scale;
    let rad = [
        corners[0] * scale,
        corners[1] * scale,
        corners[2] * scale,
        corners[3] * scale,
    ];
    let blur_px = blur.max(0.0) * scale;

    // --- 1. rounded-rect coverage into the padded canvas -------------------
    // Pixel centres sit at integer + 0.5; the shape's top-left corner is at
    // (pad, pad). Coverage is a 1-px-wide analytic AA ramp across the edge
    // (`0.5 - signed_distance`, clamped).
    let mut cov = vec![0.0f32; mw * mh];
    for y in 0..mh {
        for x in 0..mw {
            let px = x as f32 + 0.5 - pad as f32;
            let py = y as f32 + 0.5 - pad as f32;
            let sd = rrect_sd(px, py, sw, sh, rad);
            cov[y * mw + x] = (0.5 - sd).clamp(0.0, 1.0);
        }
    }

    // --- 2. separable gaussian (skipped when there is effectively no blur) --
    if blur_px > 0.5 {
        let sigma = (blur_px * 0.5).max(1e-3);
        let k = gaussian_kernel(sigma, pad);
        let mut tmp = vec![0.0f32; mw * mh];
        // horizontal pass: cov -> tmp
        for y in 0..mh {
            let row = y * mw;
            for x in 0..mw {
                let mut acc = 0.0;
                for (i, &kv) in k.iter().enumerate() {
                    let sx = x as isize + i as isize - pad as isize;
                    if sx >= 0 && (sx as usize) < mw {
                        acc += cov[row + sx as usize] * kv;
                    }
                }
                tmp[row + x] = acc;
            }
        }
        // vertical pass: tmp -> cov
        for y in 0..mh {
            for x in 0..mw {
                let mut acc = 0.0;
                for (i, &kv) in k.iter().enumerate() {
                    let sy = y as isize + i as isize - pad as isize;
                    if sy >= 0 && (sy as usize) < mh {
                        acc += tmp[sy as usize * mw + x] * kv;
                    }
                }
                cov[y * mw + x] = acc;
            }
        }
    }

    // --- 3. pack to A8 ----------------------------------------------------------
    let a8 = cov
        .iter()
        .map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
        .collect();
    ShadowMask {
        w: mw,
        h: mh,
        pad,
        a8,
    }
}

/// A square tile for **9-slicing** an outset box-shadow: the blurred mask of a
/// rounded rect with uniform `r`-DIP corners and a 1-physical-pixel flat centre.
///
/// The tile is `2*r_px + 1 + 2*pad` on a side and, crucially, does **not**
/// depend on the shadowed box's width or height - one tile serves every box
/// with the same `(r, blur, scale)`, so the cache survives a window resize
/// (only the box dimensions change). The caller cuts it into 4 corners + 4
/// edges + 1 centre and stretches the edges / centre to the box.
///
/// The slice inset (corner size, both source and destination) is
/// `(w - 1) / 2` physical px = `pad + r_px`.
pub fn nine_slice_tile(r: f32, blur: f32, scale: f32) -> ShadowMask {
    let scale = scale.max(0.01);
    let r_px = (r.max(0.0) * scale).round();
    // a box `2*r_px + 1` px wide has a 1 px flat run between its rounded
    // corners - the strip the 9-slice stretches. Feed `shadow_mask` DIPs that
    // multiply back to exactly that.
    let side_dip = (2.0 * r_px + 1.0) / scale;
    shadow_mask(side_dip, side_dip, [r_px / scale; 4], blur, scale)
}

/// Signed distance (negative inside) from `(px, py)` to a `w`x`h` rounded rect
/// whose top-left is the origin. `r` = `[tl, tr, br, bl]`; the radius for the
/// point's quadrant is used, clamped to the half-extents.
fn rrect_sd(px: f32, py: f32, w: f32, h: f32, r: [f32; 4]) -> f32 {
    let (hx, hy) = (w * 0.5, h * 0.5);
    let qx = px - hx;
    let qy = py - hy;
    let rad = match (qx > 0.0, qy > 0.0) {
        (false, false) => r[0],
        (true, false) => r[1],
        (true, true) => r[2],
        (false, true) => r[3],
    }
    .clamp(0.0, hx.min(hy));
    let dx = qx.abs() - (hx - rad);
    let dy = qy.abs() - (hy - rad);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    let inside = dx.max(dy).min(0.0);
    outside + inside - rad
}

/// Normalised 1-D gaussian sample array, length `2*radius + 1`, centred.
fn gaussian_kernel(sigma: f32, radius: usize) -> Vec<f32> {
    let two_s2 = 2.0 * sigma * sigma;
    let mut k: Vec<f32> = (0..=2 * radius)
        .map(|i| {
            let x = i as f32 - radius as f32;
            (-(x * x) / two_s2).exp()
        })
        .collect();
    let sum: f32 = k.iter().sum();
    for v in &mut k {
        *v /= sum;
    }
    k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_blur_is_a_sharp_rounded_rect() {
        let m = shadow_mask(20.0, 20.0, [4.0; 4], 0.0, 1.0);
        assert_eq!(m.pad, 1);
        assert_eq!((m.w, m.h), (22, 22));
        // dead centre is fully covered, the padded corner is empty
        assert_eq!(m.a8[m.h / 2 * m.w + m.w / 2], 255);
        assert_eq!(m.a8[0], 0);
    }

    #[test]
    fn blur_bleeds_past_the_box_and_softens_the_edge() {
        let sharp = shadow_mask(40.0, 40.0, [0.0; 4], 0.0, 1.0);
        let soft = shadow_mask(40.0, 40.0, [0.0; 4], 8.0, 1.0);
        assert!(soft.pad >= 12 && soft.w > sharp.w);

        // shape-local (x, y) in physical px -> coverage byte (origin = box TL)
        let probe = |m: &ShadowMask, x: f32, y: f32| {
            let ix = (x + m.pad as f32) as usize;
            let iy = (y + m.pad as f32) as usize;
            m.a8[iy * m.w + ix]
        };

        // 6 px past the right edge, mid-height: dark under blur, gone without it
        assert!(probe(&soft, 46.0, 20.0) > 0);
        assert_eq!(probe(&sharp, -1.0, 20.0), 0);

        // the blur turns the hard edge into a ramp - a sample right on the
        // edge sits between fully-clear and fully-opaque
        let edge = probe(&soft, 40.0, 20.0);
        assert!((10..245).contains(&edge), "edge sample {edge} not a ramp");
    }

    #[test]
    fn centre_stays_opaque_under_heavy_blur() {
        let m = shadow_mask(80.0, 80.0, [0.0; 4], 6.0, 1.0);
        assert_eq!(m.a8[m.h / 2 * m.w + m.w / 2], 255);
    }

    #[test]
    fn scale_authors_the_mask_at_physical_resolution() {
        let at1 = shadow_mask(30.0, 20.0, [5.0; 4], 4.0, 1.0);
        let at2 = shadow_mask(30.0, 20.0, [5.0; 4], 4.0, 2.0);

        // every physical dimension doubles: box, padding, buffer
        assert_eq!(at2.pad, reach_px(4.0, 2.0));
        assert_eq!(at2.pad, at1.pad * 2);
        assert_eq!(at2.w, 30 * 2 + at2.pad * 2);
        assert_eq!(at2.h, 20 * 2 + at2.pad * 2);
        // ~4x the texels at 200 %
        assert!(at2.a8.len() > at1.a8.len() * 3);

        // same shape in DIP terms: centre opaque, far corner clear, at both
        assert_eq!(at2.a8[at2.h / 2 * at2.w + at2.w / 2], 255);
        assert_eq!(at2.a8[0], 0);
    }

    #[test]
    fn nine_slice_tile_is_small_square_and_size_independent() {
        // the tile depends only on (r, blur, scale) - never on the box
        let a = nine_slice_tile(10.0, 6.0, 1.0);
        let b = nine_slice_tile(10.0, 6.0, 1.0);
        assert_eq!((a.w, a.h), (b.w, b.h));
        assert_eq!(a.w, a.h, "square");
        // 2*r + 1 flat px + 2*pad; pad = reach_px(6,1) = 9  ->  21 + 18 = 39
        assert_eq!(a.w, 2 * 10 + 1 + 2 * a.pad);
        assert_eq!(a.pad, reach_px(6.0, 1.0));
        // opaque centre, transparent outer corner, soft edge midway
        assert_eq!(a.a8[a.h / 2 * a.w + a.w / 2], 255);
        assert_eq!(a.a8[0], 0);
        // the slice inset (corner size) is (w - 1) / 2 = pad + r
        assert_eq!((a.w - 1) / 2, a.pad + 10);

        // HiDPI: physical dims scale, DIP shape identical
        let hi = nine_slice_tile(10.0, 6.0, 2.0);
        assert_eq!(hi.w, 2 * 20 + 1 + 2 * hi.pad);
        assert_eq!(hi.a8[hi.h / 2 * hi.w + hi.w / 2], 255);
    }
}
