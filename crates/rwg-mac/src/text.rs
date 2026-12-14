//! CoreText for the renderer: glyph runs drawn with `CTFontDrawGlyphs`. A
//! CSS font list becomes a `CTFont` in `rwg-text` (`coretext::font_for`), so
//! a run is drawn in the font it was measured in (ADR-0242).

use std::ptr::NonNull;

use objc2_core_foundation::{CFRetained, CGAffineTransform, CGFloat, CGPoint};
use objc2_core_graphics::{CGContext, CGGlyph};
use objc2_core_text::CTFont;
use rwg_geom::Point;
use rwg_gfx::GlyphRun;
use rwg_value::Color;

/// Draw shaped runs (ADR-0040) from the baseline-left `origin`, left to
/// right: each run's face is a `CTFont` (`rwg-text`'s CoreText shaper).
/// `set_fill` sets the context's fill colour.
pub(crate) fn draw_glyphs(
    ctx: &CGContext,
    origin: Point,
    runs: &[GlyphRun],
    color: Color,
    set_fill: impl Fn(Color),
) {
    if color.a == 0 {
        return;
    }
    set_fill(color);
    let c = Some(ctx);
    CGContext::save_g_state(c);
    // glyphs upright in the flipped space
    CGContext::set_text_matrix(
        c,
        CGAffineTransform {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: -1.0,
            tx: 0.0,
            ty: 0.0,
        },
    );
    let mut pen = origin.x as CGFloat;
    let mut ids: Vec<CGGlyph> = Vec::new();
    let mut at: Vec<CGPoint> = Vec::new();
    for run in runs {
        let Some(font) = run.face.0.downcast_ref::<CFRetained<CTFont>>() else {
            pen += run.width() as CGFloat;
            continue;
        };
        ids.clear();
        at.clear();
        for g in &run.glyphs {
            ids.push(g.id);
            // positions are in text space, which the text matrix flips
            // back: y is negated. `dy` is up, as the shaper's offsets are
            at.push(CGPoint::new(
                pen + g.dx as CGFloat,
                -(origin.y as CGFloat - g.dy as CGFloat),
            ));
            pen += g.advance as CGFloat;
        }
        if let (Some(i), Some(p)) = (
            NonNull::new(ids.as_mut_ptr()),
            NonNull::new(at.as_mut_ptr()),
        ) && !ids.is_empty()
        {
            // SAFETY: as many positions as glyphs, both live for the call
            unsafe { font.draw_glyphs(i, p, ids.len(), ctx) };
        }
    }
    CGContext::restore_g_state(c);
}
