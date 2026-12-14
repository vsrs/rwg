//! The system's materials behind the page (ADR-0247, ADR-0271).
//!
//! The window's content view holds the page's view and, below it, one
//! `NSVisualEffectView` per material the page shows. Each is the window's
//! size, masked to the boxes that show its material - a `type=system`
//! title strip, boxes with CSS `material` - so boxes of one material are
//! one view, with no seam where they meet. The page clears its pixels
//! there ([`rwg_gfx::Canvas::material`]) for the views to show through.
//! The views change only when what the page asks for does.

use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadOnly};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSImage, NSView, NSVisualEffectBlendingMode,
    NSVisualEffectMaterial as M, NSVisualEffectState, NSVisualEffectView, NSWindowOrderingMode,
};
use objc2_foundation::{MainThreadMarker, NSSize};
use rwg_geom::{Rect, Size};
use rwg_gfx::{Canvas, Corners, DisplayList, MaterialRegion};
use rwg_value::Color;
use rwg_value::names::ident;

use crate::render::Renderer;

/// The Mac's own material names (ADR-0270): AppKit's
/// `NSVisualEffectMaterial`s, in kebab case. A Windows backdrop's name
/// isn't one - [`rwg_engine::choose_material`] skips it.
pub(crate) fn material_of(name: &str) -> Option<M> {
    Some(match name {
        "titlebar" => M::Titlebar,
        ident::SELECTION => M::Selection,
        ident::MENU => M::Menu,
        "popover" => M::Popover,
        "sidebar" => M::Sidebar,
        "header-view" => M::HeaderView,
        "sheet" => M::Sheet,
        "window-background" => M::WindowBackground,
        "hud-window" => M::HUDWindow,
        "full-screen-ui" => M::FullScreenUI,
        "tool-tip" => M::ToolTip,
        "content-background" => M::ContentBackground,
        "under-window-background" => M::UnderWindowBackground,
        "under-page-background" => M::UnderPageBackground,
        _ => return None,
    })
}

/// One area of the window that shows `material`, in DIP from the top left.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Mask {
    pub material: M,
    pub rect: Rect,
    pub corners: Corners,
    pub clip: Option<Rect>,
}

/// What one frame asks for: kept, to tell when the views must change.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Wanted {
    pub size: Size,
    /// a `type=system` title strip and its material
    pub title: Option<(Rect, M)>,
    /// the boxes with CSS `material`
    pub boxes: Vec<MaterialRegion>,
}

impl Wanted {
    pub(crate) fn of(size: Size, title: Option<(Rect, M)>, list: &DisplayList) -> Wanted {
        Wanted {
            size,
            title,
            boxes: list.materials(),
        }
    }

    /// The areas, each box's material the first of its names that is the
    /// Mac's - with a `host.material` warning when none is, and the title
    /// bar's material then. A box under an `opacity` group isn't cleared
    /// (the group is drawn apart): it shows none.
    pub(crate) fn masks(&self, diagnostics: &rwg_engine::Diagnostics) -> Vec<Mask> {
        let title = self.title.map(|(rect, material)| Mask {
            material,
            rect,
            corners: Corners::ZERO,
            clip: None,
        });
        let boxes = self.boxes.iter().filter(|b| !b.in_opacity).map(|b| {
            let names: Vec<String> = b.names.split(' ').map(str::to_string).collect();
            Mask {
                material: rwg_engine::choose_material(&names, "macOS", material_of, diagnostics)
                    .unwrap_or(M::Titlebar),
                rect: b.rect,
                corners: b.corners,
                clip: b.clip,
            }
        });
        title.into_iter().chain(boxes).collect()
    }
}

/// Shape the material views under `page` to `masks`: one view per
/// material, made when first wanted, gone when no longer.
pub(crate) fn apply(page: &NSView, masks: &[Mask], size: Size, scale: f32) {
    // SAFETY: the page view's superview, the window's content view
    let Some(container) = (unsafe { page.superview() }) else {
        return;
    };
    let mtm = MainThreadMarker::from(page);
    let mut have: Vec<Retained<NSVisualEffectView>> = container
        .subviews()
        .iter()
        .filter_map(|v| v.downcast::<NSVisualEffectView>().ok())
        .collect();
    let mut kinds: Vec<M> = Vec::new();
    for m in masks {
        if !kinds.contains(&m.material) {
            kinds.push(m.material);
        }
    }
    for kind in kinds {
        let view = match have.iter().position(|e| e.material() == kind) {
            Some(i) => have.swap_remove(i),
            None => {
                let e = NSVisualEffectView::initWithFrame(
                    NSVisualEffectView::alloc(mtm),
                    container.bounds(),
                );
                e.setMaterial(kind);
                e.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                e.setState(NSVisualEffectState::FollowsWindowActiveState);
                e.setAutoresizingMask(
                    NSAutoresizingMaskOptions::ViewWidthSizable
                        | NSAutoresizingMaskOptions::ViewHeightSizable,
                );
                container.addSubview_positioned_relativeTo(
                    &e,
                    NSWindowOrderingMode::Below,
                    Some(page),
                );
                e
            }
        };
        let image = mask_image(masks.iter().filter(|m| m.material == kind), size, scale);
        view.setMaskImage(image.as_deref());
    }
    for gone in have {
        gone.removeFromSuperview();
    }
}

/// A window-sized mask: opaque where `masks` are, round corners and clips
/// kept.
fn mask_image<'a>(
    masks: impl Iterator<Item = &'a Mask>,
    size: Size,
    scale: f32,
) -> Option<Retained<NSImage>> {
    let mut r = Renderer::new(size, scale)?;
    r.render(Color::TRANSPARENT, &DisplayList::new(), None, None);
    draw_masks(&mut r, masks);
    let image = r.image()?;
    Some(NSImage::initWithCGImage_size(
        NSImage::alloc(),
        &image,
        NSSize::new(size.w as f64, size.h as f64),
    ))
}

fn draw_masks<'a>(c: &mut dyn Canvas, masks: impl Iterator<Item = &'a Mask>) {
    for m in masks {
        if let Some(clip) = m.clip {
            c.push_clip_rect(clip, Corners::ZERO);
        }
        c.fill_round_rect(m.rect, m.corners, Color::WHITE);
        if m.clip.is_some() {
            c.pop_clip();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_gfx::RecordingCanvas;

    #[derive(Default)]
    struct Recording(std::sync::Mutex<Vec<rwg_engine::Diagnostic>>);
    impl rwg_engine::DiagnosticSink for Recording {
        fn emit(&self, d: &rwg_engine::Diagnostic) {
            self.0.lock().unwrap().push(d.clone());
        }
    }

    #[test]
    fn boxes_take_the_macs_material_and_a_mask_keeps_their_shape() {
        // ADR-0271
        let mut rec = RecordingCanvas::new(Size::new(100.0, 100.0));
        rec.material(
            Rect::new(0.0, 28.0, 30.0, 72.0),
            Corners::ZERO,
            "mica-alt sidebar",
        );
        rec.push_opacity(0.5);
        rec.material(Rect::new(50.0, 50.0, 10.0, 10.0), Corners::ZERO, "sidebar");
        rec.pop_opacity();
        rec.material(
            Rect::new(40.0, 40.0, 20.0, 20.0),
            Corners::uniform(10.0),
            "mica",
        );
        let list = rec.finish();
        let strip = Rect::new(0.0, 0.0, 100.0, 28.0);
        let wanted = Wanted::of(Size::new(100.0, 100.0), Some((strip, M::Sidebar)), &list);

        let sink = std::sync::Arc::new(Recording::default());
        let masks = wanted.masks(&rwg_engine::Diagnostics::new(sink.clone()));
        let kinds: Vec<M> = masks.iter().map(|m| m.material).collect();
        assert_eq!(
            kinds,
            [M::Sidebar, M::Sidebar, M::Titlebar],
            "none under opacity"
        );
        assert_eq!(masks[1].rect, Rect::new(0.0, 28.0, 30.0, 72.0));
        let warned = sink.0.lock().unwrap();
        assert_eq!(warned.len(), 1, "mica isn't the Mac's");
        assert_eq!(warned[0].target, "host.material");

        let mut r = Renderer::new(Size::new(100.0, 100.0), 1.0).unwrap();
        r.render(Color::TRANSPARENT, &DisplayList::new(), None, None);
        draw_masks(&mut r, masks.iter().filter(|m| m.material == M::Sidebar));
        assert_eq!(r.pixel(50, 10)[3], 255, "the title strip");
        assert_eq!(r.pixel(10, 60)[3], 255, "the sidebar, meeting it");
        assert_eq!(r.pixel(80, 80)[3], 0, "the page");
        assert_eq!(r.pixel(50, 50)[3], 0, "the other material's box");
    }
}
