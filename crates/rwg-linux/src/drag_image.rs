//! Bound drag images and record only the selected element, on both hosts.
use rwg_engine::{
    Window,
    drag_drop::source::{DragImage, Request},
};
use rwg_geom::Point;

pub(crate) fn pixels(
    w: Window,
    scale: f32,
    request: &mut Request,
    render: impl FnOnce(u32, u32, f32, &rwg_gfx::DisplayList) -> Option<Vec<u8>>,
) -> Option<(u32, u32, Vec<u8>, Point)> {
    let (width, height, rgba, hot) = match request.drag.take_image(request.target) {
        DragImage::Bitmap(img, hot) => (img.width, img.height, img.rgba, hot),
        DragImage::Element(node) => {
            w.with_document(|doc| {
                // Replay only this element's span. Neighbouring content must
                // never become part of a public drag image.
                use rwg_gfx::{Canvas, RecordingCanvas};
                let rect = doc.box_of(node)?;
                let origin = doc.viewport_rect_of(node)?;
                let scale = scale.min(512.0 / rect.w.max(rect.h));
                if !(rect.w > 0. && rect.h > 0. && scale >= 0.01) {
                    return None;
                }
                let list = doc
                    .pointer_view()
                    .and_then(|v| doc.view_display_list(v))
                    .unwrap_or_else(|| doc.display_list());
                let span = list
                    .spans()
                    .iter()
                    .find(|s| s.owner == rwg_dom::node_key(node) && s.start != s.end)?;
                let mut canvas = RecordingCanvas::new(rwg_geom::Size::new(rect.w, rect.h));
                canvas.push_transform(rwg_geom::Affine::translate(-rect.x, -rect.y));
                list.replay_span(&mut canvas, *span);
                canvas.pop_transform();
                let (width, height) = (
                    (rect.w * scale).ceil() as u32,
                    (rect.h * scale).ceil() as u32,
                );
                let rgba = render(width, height, scale, &canvas.finish())?;
                Some((
                    width,
                    height,
                    rgba,
                    Point::new(
                        (request.start.x - origin.x) * scale,
                        (request.start.y - origin.y) * scale,
                    ),
                ))
            })
            .ok()??
        }
    };
    if !(1..=4096).contains(&width)
        || !(1..=4096).contains(&height)
        || rgba.len() != (width * height * 4) as usize
    {
        return None;
    }
    Some((width, height, rgba, hot))
}
