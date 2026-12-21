//! A document drawn without a window (ADR-0198): the same renderer a window
//! uses - Direct2D and DirectWrite - into an off-screen bitmap, read back
//! as RGBA. For screenshots of a page or a part of it (the documentation's
//! pictures), thumbnails and pixel tests.

use rwg_engine::Document;
use rwg_geom::{Rect, Size};

use crate::WinResult;
use crate::render::Renderer;

/// Pixels a [`snapshot`] read back: `width x height`, straight (not
/// premultiplied) RGBA, rows top to bottom.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Snapshot {
    /// The part of the picture inside `r`, given in DIPs of a snapshot
    /// taken at `scale`; clamped to the picture.
    pub fn crop(&self, r: Rect, scale: f32) -> Snapshot {
        let px = |v: f32| (v * scale).round().max(0.0) as u32;
        let x0 = px(r.x).min(self.width);
        let y0 = px(r.y).min(self.height);
        let x1 = px(r.x + r.w).clamp(x0, self.width);
        let y1 = px(r.y + r.h).clamp(y0, self.height);
        let (w, h) = (x1 - x0, y1 - y0);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in y0..y1 {
            let row = ((y * self.width + x0) * 4) as usize;
            rgba.extend_from_slice(&self.rgba[row..row + (w * 4) as usize]);
        }
        Snapshot {
            width: w,
            height: h,
            rgba,
        }
    }
}

/// Draw `doc` as it stands - call after a [`Document::pump`] - into a
/// `size` DIP surface at `scale` device pixels per DIP (`2.0` for a
/// high-DPI picture), on the document's own background.
pub fn snapshot(doc: &Document, size: Size, scale: f32) -> WinResult<Snapshot> {
    render_list(doc.display_list(), size, scale, Some(doc.background()))
}

/// Render just the balanced source span. Cropping a page snapshot would
/// bake the page background into transparent pixels (notably rounded corners).
#[cfg(feature = "system-drag-drop")]
pub(crate) fn drag_image(
    doc: &Document,
    node: rwg_dom::NodeId,
    dpi: f32,
) -> Option<(Snapshot, f32)> {
    use rwg_gfx::{Canvas, RecordingCanvas};
    let rect = doc.box_of(node)?;
    if !(rect.w > 0.0 && rect.h > 0.0) {
        return None;
    }
    let list = doc
        .pointer_view()
        .and_then(|view| doc.view_display_list(view))
        .unwrap_or_else(|| doc.display_list());
    let span = list
        .spans()
        .iter()
        .find(|s| s.owner == rwg_dom::node_key(node) && s.start != s.end)?;
    let size = Size::new(rect.w, rect.h);
    let scale = dpi.min(512.0 / rect.w.max(rect.h));
    let mut canvas = RecordingCanvas::new(size);
    canvas.push_transform(rwg_geom::Affine::translate(-rect.x, -rect.y));
    list.replay_span(&mut canvas, *span);
    canvas.pop_transform();
    let image = render_list(&canvas.finish(), size, scale, None).ok()?;
    Some((image, scale))
}

fn render_list(
    list: &rwg_gfx::DisplayList,
    size: Size,
    scale: f32,
    background: Option<rwg_value::Color>,
) -> WinResult<Snapshot> {
    let (mut renderer, bitmap) = Renderer::new_offscreen_scaled(size, scale)?;
    renderer.render(background, list, None, None, None)?;
    let width = (size.w * scale).round().max(1.0) as u32;
    let height = (size.h * scale).round().max(1.0) as u32;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    // SAFETY: `rgba` holds exactly `height` rows of `width * 4` bytes, the
    // bitmap's stride and height; the bitmap outlives the call
    unsafe { bitmap.CopyPixels(std::ptr::null(), width * 4, &mut rgba)? };
    // premultiplied BGRA -> straight RGBA
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
        let a = u32::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    Ok(Snapshot {
        width,
        height,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "system-drag-drop")]
    #[test]
    fn drag_image_preserves_corner_alpha_without_the_page_background() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(240.0, 120.0));
        doc.load_html("<style>body{margin:20px;background:#ff00ff} #note{background:#0066ff;width:80px;height:40px;border-radius:10px}</style><div id=note></div>");
        doc.pump(&mut rwg_layout::CrudeText);
        for dpi in [1.0, 1.25, 2.0] {
            let (image, _) = drag_image(&doc, doc.query("#note").unwrap(), dpi).unwrap();
            let (w, h) = (image.width as usize, image.height as usize);
            assert_eq!(w, (80.0 * dpi) as usize);
            for corner in [0, w - 1, w * (h - 1), w * h - 1] {
                assert_eq!(image.rgba[4 * corner + 3], 0);
            }
            assert!(
                image
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[3] > 0 && p[3] < 255)
            );
            let middle = 4 * ((h / 2) * w + w / 2);
            assert_eq!(&image.rgba[middle..middle + 4], &[0, 102, 255, 255]);
        }
    }

    #[test]
    fn a_snapshot_draws_the_page_at_its_scale() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(40.0, 20.0));
        doc.load_html(
            "<style>html, body { margin: 0; background: #fff } \
             #b { width: 10px; height: 10px; background: #ff0000 }</style><div id=b></div>",
        );
        doc.pump(&mut rwg_layout::CrudeText);
        let shot = snapshot(&doc, Size::new(40.0, 20.0), 2.0).expect("snapshot");
        assert_eq!((shot.width, shot.height), (80, 40));
        let at = |s: &Snapshot, x: u32, y: u32| {
            let i = ((y * s.width + x) * 4) as usize;
            [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2], s.rgba[i + 3]]
        };
        // the 10 DIP box is 20 px at 2x
        assert_eq!(at(&shot, 19, 19), [0xff, 0, 0, 0xff]);
        assert_eq!(at(&shot, 21, 5), [0xff, 0xff, 0xff, 0xff]);
        let part = shot.crop(Rect::new(0.0, 0.0, 10.0, 10.0), 2.0);
        assert_eq!((part.width, part.height), (20, 20));
        assert_eq!(at(&part, 0, 0), [0xff, 0, 0, 0xff]);
    }

    #[test]
    fn split_arrow_does_not_cover_the_shared_outer_border() {
        for rtl in [false, true] {
            let mut doc = Document::new();
            doc.set_viewport(Size::new(160.0, 80.0));
            doc.load_html("<style>html,body{margin:0;background:white} button[type=split]{box-sizing:border-box;width:120px;height:40px;border:3px solid #ff0000;border-radius:8px}</style><button id=b type=split>Save</button>");
            if rtl {
                doc.add_author_css("#b { direction:rtl }");
            }
            doc.pump(&mut rwg_layout::CrudeText);
            let shot = snapshot(&doc, Size::new(160.0, 80.0), 1.0).expect("snapshot");
            let x = if rtl { 1 } else { 118 };
            let i = (20 * shot.width + x) as usize * 4;
            assert!(
                shot.rgba[i] > 200 && shot.rgba[i + 1] < 80 && shot.rgba[i + 2] < 80,
                "outer border under arrow: {:?}",
                &shot.rgba[i..i + 4]
            );
        }
    }
}
