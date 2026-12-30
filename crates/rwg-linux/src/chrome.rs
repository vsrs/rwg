//! Linux client-side decorations. The display server owns interactive grabs.
#[cfg(feature = "x11")]
use crate::Surface;
#[cfg(feature = "x11")]
use rwg_engine::Window;
use rwg_engine::{
    CursorIcon, Document, PendingChromeCommand as Command, ThemePreference,
    TitleChromeMode as Mode, events::ChromeHit,
};
use rwg_geom::{Affine, Point, Rect, Size};
use rwg_gfx::{Canvas, Corners};
use rwg_value::Color;
#[cfg(feature = "x11")]
use x11_dl::xlib as x;

const STEP: f32 = 36.;
const BUTTONS: [Command; 3] = [Command::Minimize, Command::ToggleMaximize, Command::Close];
const RESERVED: f32 = STEP * BUTTONS.len() as f32 + 6.;

pub(crate) enum Action {
    Client,
    Handled,
    Command(Command),
    Resize(libc::c_long),
}

#[derive(Default)]
pub(crate) struct Chrome {
    mode: Option<Mode>,
    #[cfg(feature = "wayland")]
    label: Option<Box<rwg_gfx::TextRun>>,
    desktop_dark: bool,
    hover: Option<Command>,
    pressed: Option<Command>,
    pub cursor: Option<CursorIcon>,
    over_frame: bool,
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

    #[cfg(feature = "x11")]
    pub fn desktop_theme(&mut self, doc: &mut Document, dark: bool) {
        self.desktop_dark = dark;
        doc.set_dark_mode(self.mode.map_or(dark, |m| m.frame_dark_scheme(dark)));
        self.invalidate();
    }

    fn system(&self) -> bool {
        self.label().is_some() || matches!(self.mode, Some(Mode::System(_)))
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
        #[cfg(feature = "wayland")]
        {
            self.label = None;
        }
        self.cancel();
        doc.set_chrome_min_height(if self.system() { STEP } else { 0. });
        doc.set_chrome_reserved(0., if self.system() { RESERVED } else { 0. });
    }

    // Window managers read Motif decorations before mapping. Leave plain
    // windows untouched, including when a page has a text-only title.
    #[cfg(feature = "x11")]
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

    pub fn sync(&mut self, doc: &mut Document) -> bool {
        // Avoid walking documents with no title strip on every animation frame.
        if self.mode.is_none() && doc.title_chrome_content_height().is_none() {
            return false;
        }
        let mode = doc.title_chrome_mode();
        if self.mode == mode {
            return false;
        }
        self.configure(doc, mode);
        true
    }

    #[cfg(feature = "wayland")]
    pub fn html(&self) -> bool {
        self.mode.is_some()
    }

    fn label(&self) -> Option<&rwg_gfx::TextRun> {
        #[cfg(feature = "wayland")]
        {
            self.label.as_deref()
        }
        #[cfg(not(feature = "wayland"))]
        {
            None
        }
    }

    #[cfg(feature = "wayland")]
    pub fn title_changed(&mut self, title: &str) {
        if let Some(label) = &mut self.label {
            label.text = title.into();
            self.invalidate();
        }
    }

    // Only a plain Wayland window without server decorations owns a
    // separate label. Keep the shaped run key stable across hover redraws.
    #[cfg(feature = "wayland")]
    pub fn server_decorated(&mut self, server: bool, doc: &Document) -> bool {
        let plain = !server && !self.html();
        if self.label.is_some() == plain {
            return false;
        }
        self.label = plain.then(|| {
            Box::new(rwg_gfx::TextRun {
                text: doc.title().unwrap_or_else(|| "rwg".into()).into(),
                font_family: "sans-serif".into(),
                font_size: 14.,
                font_weight: 500,
                italic: false,
                color: Color::WHITE,
                letter_spacing: 0.,
                wrap_width: None,
                align: 0,
                line_height: 16.,
                underline: false,
                line_through: false,
            })
        });
        self.cancel();
        true
    }

    pub fn inset(&self) -> f32 {
        if self.label().is_some() { STEP } else { 0. }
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
        self.over_frame = false;
        self.dirty |= self.hover.take().is_some();
    }

    fn hit(&mut self, doc: &Document, p: Point, maximized: bool) -> Option<libc::c_long> {
        let resize = if (self.label().is_some() || self.mode.is_some()) && !maximized {
            let mut size = doc.viewport();
            size.h += self.inset();
            edge(p, size)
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

    #[cfg(feature = "x11")]
    pub fn motion(
        &mut self,
        doc: &mut Document,
        surface: &Surface,
        event: x::XMotionEvent,
        scale: f32,
        maximized: bool,
    ) -> bool {
        let p = Point::new(event.x as f32 / scale, event.y as f32 / scale);
        if event.state & x::Button1Mask == 0 {
            self.pending_move = None;
        }
        if let Some((x, y)) = self.drag(event.x_root, event.y_root, scale) {
            Self::move_resize(surface, event.time, x, y, 8);
            return true;
        }
        self.tracks_motion(doc, p, maximized)
    }

    pub fn drag(&mut self, x: i32, y: i32, scale: f32) -> Option<(i32, i32)> {
        let (sx, sy) = self.pending_move?;
        if sx.abs_diff(x).max(sy.abs_diff(y)) < (3. * scale).ceil() as u32 {
            return None;
        }
        self.click = None;
        self.pending_move.take()
    }

    pub fn tracks_motion(&mut self, doc: &mut Document, p: Point, maximized: bool) -> bool {
        if self.pending_move.is_some() {
            return true;
        }
        if (self.label().is_none() && self.mode.is_none())
            || doc.pointer_capture_element().is_some()
        {
            return false;
        }
        let resize = self.hit(doc, p, maximized);
        let inside = resize.is_some() || self.hover.is_some() || p.y < self.inset();
        if inside && !self.over_frame {
            doc.pointer_left();
        }
        self.over_frame = inside;
        inside || self.pressed.is_some()
    }

    pub fn draggable(&self, doc: &Document, p: Point) -> bool {
        if self.label().is_some() {
            p.y < STEP && self.hover.is_none() && self.cursor.is_none()
        } else {
            doc.hit_test_chrome(p) == ChromeHit::Drag
        }
    }

    #[cfg(feature = "x11")]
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
        match self.left(
            doc,
            p,
            maximized,
            b.type_ == x::ButtonPress,
            (b.time as u32, b.x_root, b.y_root),
        ) {
            Action::Client => return false,
            Action::Handled => (),
            Action::Command(cmd) => surface.conn.chrome(surface.window, win, cmd),
            Action::Resize(dir) => Self::move_resize(surface, b.time, b.x_root, b.y_root, dir),
        }
        true
    }

    pub fn left(
        &mut self,
        doc: &Document,
        p: Point,
        maximized: bool,
        down: bool,
        click: (u32, i32, i32),
    ) -> Action {
        let resize = self.hit(doc, p, maximized);
        if !down {
            if self.pending_move.take().is_some() {
                return Action::Handled;
            }
            if let Some(cmd) = self.pressed.take() {
                self.invalidate();
                return if self.hover == Some(cmd) {
                    Action::Command(cmd)
                } else {
                    Action::Handled
                };
            }
            return Action::Client;
        }
        let last = self.click.take();
        if self.hover.is_some() {
            self.pressed = self.hover;
            self.invalidate();
            return Action::Handled;
        }
        if let Some(edge) = resize {
            return Action::Resize(edge);
        }
        if !self.draggable(doc, p) {
            return Action::Client;
        }
        if let Some((time, x, y)) = last
            && click.0.wrapping_sub(time) <= 400
            && x.abs_diff(click.1) <= 5
            && y.abs_diff(click.2) <= 5
        {
            return Action::Command(Command::ToggleMaximize);
        }
        // A grab on the first press would divert the second click.
        self.click = Some(click);
        self.pending_move = Some((click.1, click.2));
        Action::Handled
    }

    #[cfg(feature = "x11")]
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

    #[cfg(feature = "x11")]
    pub fn draw(
        &self,
        surface: &mut Surface,
        doc: &Document,
        damage: Option<Rect>,
        active: bool,
        maximized: bool,
    ) -> Result<(), String> {
        surface.draw(|r| self.paint(r, doc, damage, active, maximized))
    }

    pub fn paint(
        &self,
        r: &mut rwg_gl::Renderer,
        doc: &Document,
        damage: Option<Rect>,
        active: bool,
        maximized: bool,
    ) -> Result<(), String> {
        let list = doc.display_list();
        if !self.system() {
            let _stats = r.replay(list, damage, doc.background())?;
            rwg_engine::frame_mark!(
                "gl",
                _stats.draws,
                _stats.quads,
                _stats.bytes,
                _stats.uploads
            );
            return Ok(());
        }
        let strip = self.strip(doc);
        let dark = self.frame_dark(doc);
        r.paint(damage, doc.background(), |r, clip| {
            if self.label().is_some() {
                let body = Rect::new(0., STEP, strip.w, doc.viewport().h);
                if let Some(mut region) = clip.intersection(body) {
                    region.y -= STEP;
                    r.push_clip_rect(body, Corners::ZERO);
                    r.push_transform(Affine::translate(0., STEP));
                    list.replay_clipped(r, region);
                    r.pop_transform();
                    r.pop_clip();
                }
            } else {
                list.replay_clipped(r, clip);
            }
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
            if let Some(label) = self.label() {
                let ink = if dark { 255 } else { 24 };
                r.push_clip_rect(
                    Rect::new(0., 0., (strip.w - RESERVED).max(0.), STEP),
                    Corners::ZERO,
                );
                let mut run = label.clone();
                run.color = Color::rgba(ink, ink, ink, if active { 235 } else { 124 });
                r.draw_text(Point::new(12., 10.), &run);
                r.pop_clip();
            } else if let Some(title) = rwg_dom::html::title_of(&doc.dom(), doc.document())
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
                // Use the ordinary quad batch. Even a tiny stroke_path
                // would allocate a 512x512 coverage mask on a text-only page.
                let at = |x, y, w, h| Rect::new(center.x + x, center.y + y, w, h);
                match cmd {
                    Command::Minimize => r.fill_rect(at(-5., 2., 10., 2.), fg),
                    Command::ToggleMaximize if maximized => {
                        r.rect(at(-6., -3., 9., 9.), Corners::ZERO, fg, 1.6);
                        r.fill_rect(at(-3., -6., 9., 1.6), fg);
                        r.fill_rect(at(4.4, -4.4, 1.6, 7.4), fg);
                    }
                    Command::ToggleMaximize => {
                        r.rect(at(-5., -5., 10., 10.), Corners::ZERO, fg, 1.6)
                    }
                    Command::Close => {
                        r.push_transform(
                            Affine::rotate(std::f32::consts::FRAC_PI_4)
                                .then(Affine::translate(center.x, center.y)),
                        );
                        r.fill_rect(Rect::new(-6., -0.8, 12., 1.6), fg);
                        r.fill_rect(Rect::new(-0.8, -6., 1.6, 12.), fg);
                        r.pop_transform();
                    }
                }
            }
        })
        .map(|_| ())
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
    #[cfg(feature = "wayland")]
    fn only_plain_client_decorations_add_a_separate_header() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(480., 240.));
        doc.load_html("<title type=system-dark>Plain</title>");
        let mut chrome = Chrome::new(&mut doc, false);
        assert!(!chrome.html());
        assert!(!chrome.server_decorated(true, &doc));
        assert_eq!(chrome.inset(), 0.);
        assert!(chrome.server_decorated(false, &doc));
        assert_eq!(chrome.inset(), STEP);
        assert_eq!(&*chrome.label().unwrap().text, "Plain");
        chrome.dirty = false;
        chrome.title_changed("Updated");
        assert!(chrome.dirty);
        assert_eq!(&*chrome.label().unwrap().text, "Updated");
        assert_eq!(chrome.hit(&doc, Point::new(40., 239.), false), None);
        assert_eq!(chrome.hit(&doc, Point::new(40., 275.), false), Some(5));
        assert!(chrome.server_decorated(true, &doc));
        assert_eq!(chrome.inset(), 0.);
        assert_eq!(chrome.hit(&doc, Point::new(40., 239.), false), None);
        chrome.server_decorated(false, &doc);
        doc.load_html("<title><div role=label>Custom</div></title>");
        doc.pump(&mut rwg_engine::CrudeText);
        assert!(chrome.sync(&mut doc));
        assert!(chrome.html());
        assert!(!chrome.server_decorated(false, &doc));
        assert_eq!(chrome.inset(), 0.);
        assert!(!chrome.system());
    }

    #[test]
    fn release_must_match_the_button_and_drag_cancels_double_click() {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(480., 240.));
        doc.load_html(
            "<title type=system><div style='height:36px;app-region:drag'>Drag</div></title>",
        );
        let mut chrome = Chrome::new(&mut doc, false);
        doc.pump(&mut rwg_engine::CrudeText);
        let close = button_rect(chrome.strip(&doc), 2).center();
        let p = Point::new(25., 15.);
        assert!(matches!(
            chrome.left(&doc, close, false, true, (1, 0, 0)),
            Action::Handled
        ));
        assert!(matches!(
            chrome.left(&doc, p, false, false, (2, 0, 0)),
            Action::Handled
        ));
        assert!(matches!(
            chrome.left(&doc, p, false, true, (5, 25, 15)),
            Action::Handled
        ));
        assert!(chrome.drag(29, 15, 2.).is_none());
        assert_eq!(chrome.drag(31, 15, 2.), Some((25, 15)));
        assert!(matches!(
            chrome.left(&doc, p, false, true, (10, 25, 15)),
            Action::Handled
        ));
        assert!(matches!(
            chrome.left(&doc, p, false, false, (20, 25, 15)),
            Action::Handled
        ));
        assert!(matches!(
            chrome.left(&doc, p, false, true, (30, 25, 15)),
            Action::Command(Command::ToggleMaximize)
        ));
        assert!(matches!(
            chrome.left(&doc, p, false, true, (31, 25, 15)),
            Action::Handled
        ));
        chrome.cancel();
        assert!(chrome.drag(100, 30, 1.).is_none());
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
