//! A tooltip is a non-interactive view of its owner (ADR-0223). Use the
//! host's poll timeout for both deadlines. Moving within a region keeps
//! its timer, and a dismissed tip stays hidden until the region changes.
use crate::{Surface, Text, menus::work_area};
use rwg_dom::NodeId;
use rwg_engine::{Document, TooltipKey};
use rwg_geom::{Point, Rect, Size};
use std::time::{Duration, Instant};
use x11_dl::{xfixes, xlib as x};

const DELAY: Duration = Duration::from_millis(500);
const LIFETIME: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(crate) struct Tips {
    key: Option<TooltipKey>,
    wheel: bool,
    at: Option<Instant>,
    pos: Point,
    window: Option<(NodeId, Box<Surface>)>,
}

impl Tips {
    #[cfg(test)]
    pub fn window_id(&self) -> Option<x::Window> {
        self.window.as_ref().map(|(_, s)| s.window)
    }

    pub fn motion(&mut self, doc: &mut Document, pos: Point, now: Instant) {
        self.pos = pos;
        let key = doc.tooltip().map(|t| t.key);
        if key != self.key {
            self.dismiss(doc);
            self.key = key;
            self.at = key.map(|_| now + DELAY);
        }
    }

    /// The final hovered element is only known after scrolling has settled.
    pub fn wheel(&mut self, doc: &mut Document, pos: Point, now: Instant) {
        self.leave(doc);
        self.pos = pos;
        self.wheel = true;
        self.at = Some(now + DELAY);
    }

    pub fn dismiss(&mut self, doc: &mut Document) {
        self.wheel = false;
        self.at = None;
        if let Some(root) = doc.tip_view() {
            doc.close_tip(root);
        }
    }

    pub fn leave(&mut self, doc: &mut Document) {
        self.dismiss(doc);
        self.key = None;
    }

    pub fn tick(&mut self, doc: &mut Document, now: Instant) {
        if self.at.is_none_or(|at| now < at) {
            return;
        }
        self.at = None;
        if doc.tip_view().is_some() {
            self.dismiss(doc);
            return;
        }
        // The layout or the hovered node may have changed during the delay.
        // Only dispatch tooltiprequest once the deadline is reached.
        doc.refresh_hover();
        if std::mem::take(&mut self.wheel) {
            self.key = doc.tooltip().map(|t| t.key);
        }
        if let Some(tip) = doc.tooltip()
            && Some(tip.key) == self.key
            && let Some(tip) = doc.resolve_tooltip(&tip)
        {
            doc.open_tip(&tip);
            self.at = Some(now + LIFETIME);
        }
    }

    pub fn timeout(&self, now: Instant) -> i32 {
        self.at.map_or(i32::MAX, |at| {
            (at.saturating_duration_since(now).as_secs_f64() * 1000.).ceil() as i32
        })
    }

    pub fn open(
        &mut self,
        owner: &Surface,
        doc: &mut Document,
        text: &mut Text,
        root: NodeId,
        scale: f32,
    ) {
        if doc.tip_view() != Some(root) {
            return;
        }
        let size = doc.fit_tip(text, root);
        if doc.tip_view() != Some(root) {
            return;
        }
        match tip_window(owner, self.pos, size, scale) {
            Ok(surface) => self.window = Some((root, Box::new(surface))),
            Err(error) => {
                eprintln!("X11 tooltip: {error}");
                self.dismiss(doc);
            }
        }
    }

    pub fn close(&mut self, root: NodeId, doc: &Document) {
        if self.window.as_ref().is_some_and(|(id, _)| *id == root) {
            self.window = None;
            // A document replacement can close the view independently
            // of input. Preserve an already scheduled replacement tip.
            if self.at.is_some() && doc.tip_view().is_none() && doc.tooltip().is_none() {
                self.at = None;
                self.key = None;
            }
        }
    }

    pub fn draw(&mut self, doc: &Document) -> Result<(), String> {
        if let Some((root, surface)) = &mut self.window
            && let Some(list) = doc.view_display_list(*root)
        {
            surface.draw(|r| r.replay(list, None, doc.background()))?;
            surface.swap()?;
        }
        Ok(())
    }

    pub fn expose(&mut self, id: x::Window) -> Result<bool, String> {
        if let Some((_, surface)) = &mut self.window
            && surface.window == id
        {
            surface.swap()?;
            return Ok(true);
        }
        Ok(false)
    }
}

fn placement(work: Rect, pos: Point, size: Size, scale: f32) -> Rect {
    let w = (size.w * scale).ceil().clamp(1., work.w);
    let h = (size.h * scale).ceil().clamp(1., work.h);
    let below = pos.y + (20. * scale).ceil();
    let y = if below + h <= work.bottom() {
        below
    } else {
        pos.y - h - (4. * scale).ceil()
    };
    Rect::new(
        pos.x.clamp(work.x, work.right() - w),
        y.clamp(work.y, work.bottom() - h),
        w,
        h,
    )
}

fn tip_window(owner: &Surface, pos: Point, size: Size, scale: f32) -> Result<Surface, String> {
    let c = &owner.conn;
    let work = work_area(c, Rect::new(pos.x, pos.y, 1., 1.));
    let rect = placement(work, pos, size, scale);
    let mut surface = Surface::create(c.clone(), "rwg tooltip", rect.w as _, rect.h as _, scale)?;
    surface.draw(|r| {
        r.set_fonts(Box::<Text>::default());
        Ok(())
    })?;
    // The tooltip must never receive pointer events or cause the owner to
    // lose hover. An empty input shape also allows clicks through the tip.
    let fixes = xfixes::Xlib::open().map_err(|e| e.to_string())?;
    const SHAPE_INPUT: i32 = 2;
    // SAFETY: the display and unmapped XID are live. XFixes copies the
    // empty region before it is destroyed on the same connection.
    unsafe {
        let (mut major, mut minor) = (0, 0);
        if (fixes.XFixesQueryVersion)(c.d, &mut major, &raw mut minor) == 0 || major < 2 {
            return Err("XFixes 2 required for input-transparent tips".into());
        }
        let region = (fixes.XFixesCreateRegion)(c.d, std::ptr::null_mut(), 0);
        (fixes.XFixesSetWindowShapeRegion)(c.d, surface.window, SHAPE_INPUT, 0, 0, region);
        (fixes.XFixesDestroyRegion)(c.d, region);
    }
    c.property32(
        surface.window,
        c.atom(c"_NET_WM_WINDOW_TYPE"),
        x::XA_ATOM,
        &[c.atom(c"_NET_WM_WINDOW_TYPE_TOOLTIP")],
    );
    surface.map_popup(owner.window, rect.x as _, rect.y as _);
    Ok(surface)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::CrudeText;

    #[test]
    fn delay_lifetime_and_suppression_follow_the_hover_region() {
        let mut doc = Document::new();
        doc.load_html(
            "<style>body{margin:0}div{height:40px}</style>\
            <div title=First>A</div><div tooltip='&lt;b&gt;Second&lt;/b&gt;'>B</div>",
        );
        doc.set_viewport(Size::new(300., 200.));
        doc.pump(&mut CrudeText);
        let mut tips = Tips::default();
        let now = Instant::now();
        let hover = |t: &mut Tips, doc: &mut Document, x, y, at| {
            let p = Point::new(x, y);
            doc.pointer_moved(p, Default::default(), 0);
            t.motion(doc, p, at);
        };
        hover(&mut tips, &mut doc, 8., 10., now);
        let due = now + DELAY;
        let early = due - Duration::from_millis(1);
        hover(&mut tips, &mut doc, 80., 12., early);
        tips.tick(&mut doc, early);
        assert!(doc.tip_view().is_none());
        assert_eq!(tips.timeout(early), 1);
        tips.tick(&mut doc, due);
        assert!(doc.tip_view().is_some());
        assert_eq!(tips.timeout(due), 5000);
        let end = due + LIFETIME;
        tips.tick(&mut doc, end);
        assert!(doc.tip_view().is_none());
        hover(&mut tips, &mut doc, 40., 10., end);
        assert_eq!(tips.timeout(end), i32::MAX);
        hover(&mut tips, &mut doc, 40., 50., end);
        tips.tick(&mut doc, end + DELAY);
        assert!(doc.tip_view().is_some());
        assert!(doc.query("rwg-tip b").is_some());
        tips.leave(&mut doc);
        assert!(doc.tip_view().is_none());
        hover(&mut tips, &mut doc, 40., 50., end + DELAY);
        tips.dismiss(&mut doc);
        tips.tick(&mut doc, end + 2 * DELAY);
        assert!(doc.tip_view().is_none());
        let p = Point::new(40., 50.);
        tips.wheel(&mut doc, p, end + 3 * DELAY);
        tips.wheel(&mut doc, p, end + 4 * DELAY);
        tips.tick(&mut doc, end + 4 * DELAY);
        assert!(doc.tip_view().is_none());
        tips.tick(&mut doc, end + 5 * DELAY);
        assert!(doc.tip_view().is_some());
    }

    #[test]
    fn placement_flips_and_clamps_on_offset_monitors() {
        let area = Rect::new(-900., 30., 900., 600.);
        let size = Size::new(100., 40.);
        assert_eq!(
            placement(area, Point::new(-300., 40.), size, 1.5),
            Rect::new(-300., 70., 150., 60.)
        );
        assert_eq!(
            placement(area, Point::new(-10., 610.), size, 1.5),
            Rect::new(-150., 544., 150., 60.)
        );
    }
}
