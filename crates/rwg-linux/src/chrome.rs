//! Client-side decorations for HTML title bars. Only the caption and edge
//! hit tests live here. X11 still manages placement, stacking and resizing.
use crate::Surface;
use rwg_engine::{
    CursorIcon, Document, PendingChromeCommand as Command, ThemePreference,
    TitleChromeMode as Mode, Window, events::ChromeHit,
};
use rwg_geom::{Point, Rect, Size};
use rwg_gfx::{Canvas, Corners, PathBuilder, Stroke};
use rwg_value::Color;
use x11_dl::xlib as x;

const STEP: f32 = 36.;
const BUTTONS: [Command; 3] = [Command::Minimize, Command::ToggleMaximize, Command::Close];
const RESERVED: f32 = STEP * BUTTONS.len() as f32 + 6.;

#[derive(Default)]
pub(crate) struct Chrome {
    mode: Option<Mode>,
    desktop_dark: bool,
    hover: Option<Command>,
    pressed: Option<Command>,
    pub cursor: Option<CursorIcon>,
    click: Option<(u32, i32, i32)>,
    pending_move: Option<(i32, i32)>,
    pub dirty: bool,
}

fn edge(p: Point, size: Size) -> Option<(libc::c_long, CursorIcon)> {
    use CursorIcon::*;
    // _NET_WM_MOVERESIZE directions run clockwise from the top left.
    match (p.x < 5., p.y < 5., p.x >= size.w - 5., p.y >= size.h - 5.) {
        (true, true, _, _) => Some((0, NwseResize)),
        (_, true, true, _) => Some((2, NeswResize)),
        (_, _, true, true) => Some((4, NwseResize)),
        (true, _, _, true) => Some((6, NeswResize)),
        (_, true, _, _) => Some((1, NsResize)),
        (_, _, true, _) => Some((3, EwResize)),
        (_, _, _, true) => Some((5, NsResize)),
        (true, _, _, _) => Some((7, EwResize)),
        _ => None,
    }
}

fn button_rect(strip: Rect, index: usize) -> Rect {
    Rect::new(strip.w - RESERVED + STEP * index as f32, 0., STEP, strip.h)
}

impl Chrome {
    pub fn new(doc: &mut Document, desktop_dark: bool) -> Self {
        let mut chrome = Self {
            desktop_dark,
            ..Self::default()
        };
        chrome.configure(doc, doc.title_chrome_mode());
        chrome
    }

    #[cfg(feature = "desktop")]
    pub fn desktop_theme(&mut self, doc: &mut Document, dark: bool) {
        self.desktop_dark = dark;
        doc.set_dark_mode(self.mode.map_or(dark, |m| m.frame_dark_scheme(dark)));
        self.invalidate();
    }

    fn system(&self) -> bool {
        matches!(self.mode, Some(Mode::System(_)))
    }

    pub fn frame_dark(&self, doc: &Document) -> bool {
        let dark = doc.dark_scheme();
        self.mode.map_or(dark, |mode| mode.frame_dark_scheme(dark))
    }

    fn configure(&mut self, doc: &mut Document, mode: Option<Mode>) {
        if self.mode == mode {
            return;
        }
        let forced = |m| {
            matches!(
                m,
                Some(Mode::System(ThemePreference::Dark | ThemePreference::Light))
            )
        };
        if forced(mode) || forced(self.mode) {
            doc.set_dark_mode(mode.map_or(self.desktop_dark, |m| {
                m.frame_dark_scheme(self.desktop_dark)
            }));
        }
        self.mode = mode;
        self.cancel();
        doc.set_chrome_min_height(if self.system() { STEP } else { 0. });
        doc.set_chrome_reserved(0., if self.system() { RESERVED } else { 0. });
    }

    // Window managers read Motif decorations before mapping. Leave plain
    // windows untouched, including when a page has a text-only title.
    pub fn decorations(&self, surface: &Surface) {
        let c = &surface.conn;
        let atom = c.atom(c"_MOTIF_WM_HINTS");
        if self.mode.is_some() {
            c.property32(surface.window, atom, atom, &[2, 0, 0, 0, 0]);
        } else {
            // SAFETY: this live window belongs to the calling host.
            unsafe {
                (c.x.XDeleteProperty)(c.d, surface.window, atom);
            }
        }
    }

    pub fn sync(&mut self, doc: &mut Document, surface: &Surface) -> bool {
        // Avoid walking documents with no title strip on every animation frame.
        if self.mode.is_none() && doc.title_chrome_content_height().is_none() {
            return false;
        }
        let mode = doc.title_chrome_mode();
        if self.mode == mode {
            return false;
        }
        self.configure(doc, mode);
        self.decorations(surface);
        true
    }

    pub fn strip(&self, doc: &Document) -> Rect {
        Rect::new(
            0.,
            0.,
            doc.viewport().w,
            doc.title_chrome_content_height().unwrap_or(STEP).max(STEP),
        )
    }

    pub fn invalidate(&mut self) {
        self.dirty |= self.system();
    }

    pub fn cancel(&mut self) {
        self.leave();
        self.pressed = None;
        self.click = None;
        self.pending_move = None;
        self.invalidate();
    }

    pub fn leave(&mut self) {
        self.cursor = None;
        self.dirty |= self.hover.take().is_some();
    }

    fn hit(&mut self, doc: &Document, p: Point, maximized: bool) -> Option<libc::c_long> {
        let resize = if self.mode.is_some() && !maximized {
            edge(p, doc.viewport())
        } else {
            None
        };
        self.cursor = resize.map(|(_, cursor)| cursor);
        let mut hover = None;
        if self.system() && resize.is_none() {
            let strip = self.strip(doc);
            hover = BUTTONS
                .iter()
                .enumerate()
                .find_map(|(i, &cmd)| button_rect(strip, i).contains(p).then_some(cmd));
        }
        self.dirty |= self.hover != hover;
        self.hover = hover;
        resize.map(|(direction, _)| direction)
    }

    pub fn motion(
        &mut self,
        doc: &mut Document,
        surface: &Surface,
        event: x::XMotionEvent,
        scale: f32,
        maximized: bool,
    ) -> bool {
        if let Some((x, y)) = self.pending_move {
            if event.state & x::Button1Mask == 0 {
                self.pending_move = None;
            } else {
                if event.x_root.abs_diff(x).max(event.y_root.abs_diff(y))
                    >= (3. * scale).ceil() as u32
                {
                    self.pending_move = None;
                    self.click = None;
                    Self::move_resize(surface, event.time, x, y, 8);
                }
                return true;
            }
        }
        if self.mode.is_none() || doc.pointer_capture_element().is_some() {
            return false;
        }
        let p = Point::new(event.x as f32 / scale, event.y as f32 / scale);
        let prev = self.hover.is_some() || self.cursor.is_some();
        let resize = self.hit(doc, p, maximized);
        let inside = resize.is_some() || self.hover.is_some();
        if inside && !prev {
            doc.pointer_left();
        }
        inside || self.pressed.is_some()
    }

    pub fn button(
        &mut self,
        doc: &Document,
        surface: &Surface,
        win: Window,
        b: x::XButtonEvent,
        scale: f32,
        maximized: bool,
    ) -> bool {
        if b.button != 1 || doc.pointer_capture_element().is_some() {
            return false;
        }
        let p = Point::new(b.x as f32 / scale, b.y as f32 / scale);
        let resize = self.hit(doc, p, maximized);
        let c = &surface.conn;
        if b.type_ == x::ButtonRelease {
            if self.pending_move.take().is_some() {
                return true;
            }
            if let Some(cmd) = self.pressed.take() {
                self.invalidate();
                if self.hover == Some(cmd) {
                    c.chrome(surface.window, win, cmd);
                }
                return true;
            }
            return false;
        }
        let last = self.click.take();
        if self.hover.is_some() {
            self.pressed = self.hover;
            self.invalidate();
            return true;
        }
        let direction = if let Some(edge) = resize {
            edge
        } else if doc.hit_test_chrome(p) == ChromeHit::Drag {
            let click = (b.time as u32, b.x_root, b.y_root);
            if let Some((time, x, y)) = last
                && click.0.wrapping_sub(time) <= 400
                && x.abs_diff(b.x_root) <= 5
                && y.abs_diff(b.y_root) <= 5
            {
                c.chrome(surface.window, win, Command::ToggleMaximize);
                return true;
            }
            // Starting a WM grab on the first press would also divert the
            // second click. Wait until the pointer actually starts moving.
            self.click = Some(click);
            self.pending_move = Some((b.x_root, b.y_root));
            return true;
        } else {
            return false;
        };
        Self::move_resize(surface, b.time, b.x_root, b.y_root, direction);
        true
    }

    fn move_resize(surface: &Surface, time: x::Time, x: i32, y: i32, direction: libc::c_long) {
        let c = &surface.conn;
        // The WM needs the pointer for its interactive move/resize loop.
        // SAFETY: the button press was received on this live display.
        unsafe {
            (c.x.XUngrabPointer)(c.d, time);
        }
        c.message(
            c.root(),
            surface.window,
            c"_NET_WM_MOVERESIZE",
            [x as _, y as _, direction, 1, 1],
        );
    }

    pub fn draw(
        &self,
        surface: &mut Surface,
        doc: &Document,
        damage: Option<Rect>,
        active: bool,
        maximized: bool,
    ) -> Result<(), String> {
        let list = doc.display_list();
        surface.draw(|r| {
            if !self.system() {
                return r.replay(list, damage, doc.background()).map(|_| ());
            }
            let strip = self.strip(doc);
            let dark = self.frame_dark(doc);
            r.paint(damage, doc.background(), |r, clip| {
                list.replay_clipped(r, clip);
                if clip.intersection(strip).is_none() {
                    return;
                }
                // The system strip owns its background. Replay just its
                // foreground, including any interactive controls (ADR-0294).
                r.fill_rect(
                    strip,
                    if dark {
                        Color::rgb(47, 48, 51)
                    } else {
                        Color::rgb(235, 236, 239)
                    },
                );
                if let Some(title) = rwg_dom::html::title_of(&doc.dom(), doc.document())
                    && let Some(span) = list.span_for_owner(rwg_dom::node_key(title))
                {
                    r.push_clip_rect(
                        Rect::new(0., 0., (strip.w - RESERVED).max(0.), strip.h),
                        Corners::ZERO,
                    );
                    list.replay_range_foreground(r, span.start as usize..span.end as usize);
                    r.pop_clip();
                }
                r.fill_rect(
                    Rect::new(0., strip.h - 1., strip.w, 1.),
                    Color::rgba(0, 0, 0, 35),
                );
                for (i, cmd) in BUTTONS.into_iter().enumerate() {
                    let center = button_rect(strip, i).center();
                    let hot = self.hover == Some(cmd);
                    let pressed = hot && self.pressed == Some(cmd);
                    let ink = if dark { 255 } else { 24 };
                    let mut fg = Color::rgba(ink, ink, ink, if active || hot { 235 } else { 124 });
                    if hot || cmd == Command::Close {
                        let bg = if hot && cmd == Command::Close {
                            fg = Color::WHITE;
                            if pressed {
                                Color::rgb(171, 35, 38)
                            } else {
                                Color::rgb(210, 50, 53)
                            }
                        } else {
                            Color::rgba(
                                ink,
                                ink,
                                ink,
                                if pressed {
                                    64
                                } else if hot {
                                    39
                                } else {
                                    22
                                },
                            )
                        };
                        r.fill_round_rect(
                            Rect::new(center.x - 12., center.y - 12., 24., 24.),
                            Corners::uniform(12.),
                            bg,
                        );
                    }
                    let mut path = PathBuilder::new();
                    let at = |x, y| Point::new(center.x + x, center.y + y);
                    match cmd {
                        Command::Minimize => {
                            path.move_to(at(-5., 3.)).line_to(at(5., 3.));
                        }
                        Command::ToggleMaximize => {
                            let (a, b) = if maximized { (-5., 2.) } else { (-4., 4.) };
                            path.move_to(at(a, -b))
                                .line_to(at(b, -b))
                                .line_to(at(b, -a))
                                .line_to(at(a, -a))
                                .line_to(at(a, -b));
                            if maximized {
                                path.move_to(at(-2., -3.))
                                    .line_to(at(-2., -5.))
                                    .line_to(at(5., -5.))
                                    .line_to(at(5., 2.))
                                    .line_to(at(3., 2.));
                            }
                        }
                        Command::Close => {
                            path.move_to(at(-4., -4.))
                                .line_to(at(4., 4.))
                                .move_to(at(-4., 4.))
                                .line_to(at(4., -4.));
                        }
                    }
                    r.stroke_path(&path.build(), &Stroke::new(1.6), fg);
                }
            })
            .map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edges_run_clockwise_and_leave_the_interior_alone() {
        let size = Size::new(800., 500.);
        for (i, (x, y)) in [
            (1., 1.),
            (400., 1.),
            (799., 1.),
            (799., 300.),
            (799., 499.),
            (400., 499.),
            (1., 499.),
            (1., 300.),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(edge(Point::new(x, y), size).unwrap().0, i as libc::c_long);
        }
        assert!(edge(Point::new(400., 300.), size).is_none());
    }

    #[test]
    fn system_reserves_controls_and_custom_preserves_the_authors_buttons() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(800., 500.));
        doc.load_html("<title type=system-dark><div style='height:48px'>Label</div></title>");
        let mut frame = Chrome::new(&mut doc, false);
        doc.pump(&mut rwg_engine::CrudeText);
        let strip = frame.strip(&doc);
        assert!(strip.h >= 48.);
        for (i, cmd) in BUTTONS.into_iter().enumerate() {
            assert_eq!(frame.hit(&doc, button_rect(strip, i).center(), false), None);
            assert_eq!(frame.hover, Some(cmd));
        }
        let corner = Point::new(798., 2.);
        assert_eq!(frame.hit(&doc, corner, false), Some(2));
        assert_eq!(frame.hit(&doc, corner, true), None);
        frame.configure(&mut doc, Some(Mode::Custom));
        frame.hit(&doc, button_rect(strip, 2).center(), false);
        assert_eq!(frame.hover, None);
        frame.configure(&mut doc, None);
        assert_eq!(frame.hit(&doc, corner, false), None);
    }
}
