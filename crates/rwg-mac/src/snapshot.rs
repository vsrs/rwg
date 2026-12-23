//! Pictures: a document drawn without a window ([`snapshot`], as
//! `rwg::win::snapshot` on Windows, ADR-0198), and what a window shows,
//! for checking by eye without screen recording rights.
//!
//! `RWG_MAC_DUMP=<file.png>` has every window write itself to that file
//! after each frame: its frame view's layer tree, title bar included,
//! rendered by Core Animation (`renderInContext:`) - what the compositor
//! shows, the contents' orientation, gravity and scale included. (The
//! page view's own layer alone renders upside down: it is
//! `geometryFlipped`, which its superlayer undoes on screen.)

use objc2::AnyThread;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_foundation::CGFloat;
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage,
    CGImageAlphaInfo, CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::NSDictionary;
use objc2_quartz_core::CALayer;
use rwg_engine::Document;
use rwg_geom::{Rect, Size};

use crate::render::Renderer;
use crate::{Error, Result};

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
/// `size` DIP surface at `scale` device pixels per DIP (`2.0` for a Retina
/// picture), on the document's own background: the renderer a window
/// uses, CoreGraphics and CoreText.
pub fn snapshot(doc: &Document, size: Size, scale: f32) -> Result<Snapshot> {
    let mut r = Renderer::new(size, scale).ok_or(Error::NoBitmap)?;
    r.render(doc.background(), doc.display_list(), None, None);
    let (width, height) = r.px();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            rgba.extend_from_slice(&r.pixel(x, y));
        }
    }
    Ok(Snapshot {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

/// Replay only the source subtree. Keep the full page out of the preview.
#[cfg(feature = "system-drag-drop")]
pub(crate) fn drag_image(doc: &Document, node: rwg_dom::NodeId, dpi: f32) -> Option<Renderer> {
    use rwg_gfx::{Canvas, RecordingCanvas};
    let rect = doc.box_of(node)?;
    let scale = dpi.min(512.0 / rect.w.max(rect.h));
    if !(rect.w > 0. && rect.h > 0. && scale >= 0.01) {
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
    let mut canvas = RecordingCanvas::new(size);
    canvas.push_transform(rwg_geom::Affine::translate(-rect.x, -rect.y));
    list.replay_span(&mut canvas, *span);
    canvas.pop_transform();
    let mut renderer = Renderer::new(size, scale)?;
    renderer.render(rwg_value::Color::TRANSPARENT, &canvas.finish(), None, None);
    Some(renderer)
}

/// `image` as PNG bytes.
pub(crate) fn png(image: &CGImage) -> Option<Vec<u8>> {
    let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), image);
    // SAFETY: no properties
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(data.to_vec())
}

/// `layer`, `w` x `h` points at `scale`, rendered as the compositor would
/// show it: top row first.
pub(crate) fn render_layer(
    layer: &CALayer,
    w: f64,
    h: f64,
    scale: f64,
) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
    // SAFETY: a constant CoreGraphics exports
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let (pw, ph) = ((w * scale).ceil() as usize, (h * scale).ceil() as usize);
    let info = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
    // SAFETY: CoreGraphics allocates the pixels
    let ctx = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            pw.max(1),
            ph.max(1),
            8,
            0,
            Some(&space),
            info,
        )
    }?;
    CGContext::scale_ctm(Some(&ctx), scale as CGFloat, scale as CGFloat);
    layer.renderInContext(&ctx);
    CGBitmapContextCreateImage(Some(&ctx))
}

/// Write `layer` to the `RWG_MAC_DUMP` file, if that is set.
pub(crate) fn dump(layer: &CALayer, w: f64, h: f64, scale: f64) {
    let Some(path) = std::env::var_os("RWG_MAC_DUMP") else {
        return;
    };
    if let Some(bytes) = render_layer(layer, w, h, scale).as_deref().and_then(png) {
        let _ = std::fs::write(&path, bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "system-drag-drop")]
    #[test]
    fn drag_preview_is_transparent_and_bounded() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(900., 160.));
        doc.load_html("<style>body{margin:20px;background:#ff00ff} #note{background:#0066ff;width:80px;height:40px;border-radius:10px} #big{width:800px;height:60px;background:red}</style><div id=note></div><div id=big></div>");
        doc.pump(&mut rwg_layout::CrudeText);
        for dpi in [1., 1.25, 2.] {
            let r = drag_image(&doc, doc.query("#note").unwrap(), dpi).unwrap();
            let (w, h) = r.px();
            assert_eq!(w, (80. * dpi) as usize);
            for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
                assert_eq!(r.pixel(x, y)[3], 0);
            }
            assert_eq!(r.pixel(w / 2, h / 2), [0, 102, 255, 255]);
            assert!((0..w).any(|x| (1..255).contains(&r.pixel(x, 0)[3])));
        }
        assert_eq!(
            drag_image(&doc, doc.query("#big").unwrap(), 2.)
                .unwrap()
                .px()
                .0,
            512
        );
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

    /// `RWG_MAC_DUMP`'s picture: a layer tree as the compositor shows it -
    /// a sublayer at the bottom of an unflipped layer comes out at the
    /// bottom, at the scale asked - and its PNG reads back the same.
    #[test]
    fn a_layer_renders_as_shown_and_encodes_as_png() {
        use objc2_core_foundation::{CGPoint, CGRect, CGSize};
        use objc2_core_graphics::CGColor;
        let root = CALayer::new();
        root.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(20.0, 10.0)));
        root.setBackgroundColor(Some(&CGColor::new_srgb(1.0, 1.0, 1.0, 1.0)));
        let low = CALayer::new();
        low.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(20.0, 4.0)));
        low.setBackgroundColor(Some(&CGColor::new_srgb(1.0, 0.0, 0.0, 1.0)));
        root.addSublayer(&low);
        let image = render_layer(&root, 20.0, 10.0, 2.0).expect("an image");
        assert_eq!(
            (CGImage::width(Some(&image)), CGImage::height(Some(&image))),
            (40, 20)
        );
        let bytes = png(&image).expect("png");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let rep = NSBitmapImageRep::imageRepWithData(&objc2_foundation::NSData::with_bytes(&bytes))
            .expect("decodes");
        let red = |x: isize, y: isize| {
            let c = rep.colorAtX_y(x, y).expect("a pixel");
            c.redComponent() > 0.9 && c.greenComponent() < 0.1
        };
        assert!(red(5, 19), "the bottom rows");
        assert!(!red(5, 2), "not the top");
    }
}
