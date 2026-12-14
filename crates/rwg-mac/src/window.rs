//! A window's state: its document, renderer and timers, and what one frame
//! does - pump the document, draw what changed, hand the view the picture
//! (ADR-0241).
//!
//! AppKit calls that may call back into the view (a title, closing) are
//! queued in [`WindowState::deferred`] and made once the state is no longer
//! borrowed ([`crate::view::RwgView::with_state`]), as `rwg-win` does.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use block2::RcBlock;
use objc2::Message;
use objc2::rc::{Retained, Weak};
use objc2_core_foundation::{CFRetained, CFType};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, NSTimer};
use rwg_engine::{CursorIcon, Document, ScrollbarPart};
use rwg_geom::{Point, Rect, Size};

use crate::render::Renderer;
use crate::view::RwgView;

/// The text measurer every window shares.
pub(crate) type SharedMeasure = Rc<RefCell<Box<dyn rwg_layout::TextMeasure>>>;

/// An animation frame's interval (ADR-0094), as on Windows.
const ANIMATION_FRAME_MS: u32 = 16;

/// An AppKit call a handler wants made after it returns.
pub(crate) enum Deferred {
    /// the window's title (ADR-0216)
    Title(String),
    /// close the window: its hooks agreed (ADR-0214)
    Destroy,
    /// tell the input method (ADR-0244)
    Ime(crate::ime::ImeOps),
    /// the window's frame dark or light, as the page's colour scheme
    /// (ADR-0245)
    DarkFrame(bool),
    /// open or close a view's window (ADR-0254)
    View(rwg_engine::ViewRequest),
    /// an author-drawn caption button was clicked (ADR-0247)
    Chrome(rwg_engine::PendingChromeCommand),
    /// a press on an `app-region: drag` surface moves the window
    /// (ADR-0247)
    WindowDrag(Retained<objc2_app_kit::NSEvent>),
    /// a double click there: the title bar's double-click action
    TitleDoubleClick,
    /// the traffic lights centred in a title strip this tall (ADR-0272)
    TrafficLights(f32),
    /// the material views under the page, reshaped (ADR-0271)
    Materials(Vec<crate::materials::Mask>, Size, f32),
    /// VoiceOver's events for an update (ADR-0248)
    #[cfg(feature = "a11y")]
    A11yEvents(rwg_accesskit_macos::QueuedEvents),
    /// send the accessibility change held back, after this long
    #[cfg(feature = "a11y")]
    A11yLater(std::time::Duration),
}

/// One repeating timer and the interval it was made with.
struct Timer {
    timer: Retained<NSTimer>,
    ms: u32,
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.timer.invalidate();
    }
}

pub(crate) struct WindowState {
    pub(crate) doc: Document,
    pub(crate) window: rwg_engine::Window,
    /// physical px per DIP (`backingScaleFactor`)
    pub(crate) scale: f32,
    pub(crate) measure: SharedMeasure,
    renderer: Option<Renderer>,
    /// the last frame, for the view's layer
    pub(crate) image: Option<CFRetained<CGImage>>,
    pub(crate) cursor: CursorIcon,
    /// where the pointer last was, in DIP
    pub(crate) mouse: Point,
    /// a scrollbar thumb being dragged and where on it it was grabbed
    pub(crate) sb_drag: Option<(ScrollbarPart, f32)>,
    animation: Option<Timer>,
    #[cfg(feature = "vsync")]
    pub(crate) clock: crate::frame_clock::Clock,
    caret: Option<Timer>,
    /// text input and the input method's composition (ADR-0244)
    pub(crate) ime: crate::ime::Ime,
    /// secure event input, for a password field (ADR-0255)
    pub(crate) secure: crate::ime::SecureInput,
    /// one of the document's windows is key
    pub(crate) key: bool,
    /// whether the frame was last made dark
    pub(crate) frame_dark: Option<bool>,
    /// modal windows open over this one: its input is theirs (ADR-0246)
    pub(crate) blocked: u32,
    /// the window this one, a modal one, blocks
    pub(crate) modal_owner: Option<rwg_engine::Window>,
    /// the views shown in windows of their own (ADR-0254)
    pub(crate) views: Vec<crate::views::ViewEntry>,
    /// where a `<select>`'s dropdown goes (ADR-0222)
    pub(crate) placement: rwg_engine::SelectPopupPlacement,
    /// hover tips' timing (ADR-0254)
    pub(crate) tips: crate::tooltip::Tips,
    /// the page draws the title bar (`<title>` with markup, ADR-0247)
    pub(crate) chrome: Option<rwg_engine::TitleChromeMode>,
    /// a `type=system` strip's material (ADR-0247)
    pub(crate) title_material: Option<objc2_app_kit::NSVisualEffectMaterial>,
    /// the system's title bar height, the strip's least (ADR-0247)
    pub(crate) title_bar: f32,
    /// the strip height the traffic lights were last centred in
    /// (ADR-0272); `None` while the system's own place does
    pub(crate) traffic_lights_at: Option<f32>,
    /// what the material views were last shaped to (ADR-0271)
    materials: Option<crate::materials::Wanted>,
    /// VoiceOver's adapter (ADR-0248)
    #[cfg(feature = "a11y")]
    pub(crate) a11y: Option<crate::a11y::A11y>,
    pub(crate) deferred: Vec<Deferred>,
}

impl WindowState {
    pub(crate) fn new(
        doc: Document,
        window: rwg_engine::Window,
        scale: f32,
        measure: SharedMeasure,
    ) -> Self {
        WindowState {
            doc,
            window,
            scale,
            measure,
            renderer: None,
            image: None,
            cursor: CursorIcon::Default,
            mouse: Point::new(-1.0, -1.0),
            sb_drag: None,
            animation: None,
            #[cfg(feature = "vsync")]
            clock: Default::default(),
            caret: None,
            ime: Default::default(),
            secure: Default::default(),
            key: false,
            frame_dark: None,
            blocked: 0,
            modal_owner: None,
            views: Vec::new(),
            placement: rwg_engine::SelectPopupPlacement::default(),
            tips: Default::default(),
            chrome: None,
            title_material: None,
            title_bar: 0.0,
            traffic_lights_at: None,
            materials: None,
            #[cfg(feature = "a11y")]
            a11y: None,
            deferred: Vec::new(),
        }
    }

    /// Pump the document and draw what changed.
    pub(crate) fn pump_and_present(&mut self, view: &RwgView) {
        let stats = self.doc.pump_timed(&mut **self.measure.borrow_mut());
        self.after_pump(view);
        self.update_a11y(stats.changed);
        if stats.changed {
            self.present(view, stats.damage);
        }
        if stats.views {
            self.render_views();
        }
    }

    /// Pump and draw everything: a new size, a new scale.
    pub(crate) fn pump_and_present_all(&mut self, view: &RwgView) {
        self.doc.pump_timed(&mut **self.measure.borrow_mut());
        self.after_pump(view);
        self.update_a11y(true);
        self.present(view, None);
        self.render_views();
    }

    /// After a pump: VoiceOver gets what changed (ADR-0248).
    #[cfg_attr(not(feature = "a11y"), allow(unused_variables))]
    fn update_a11y(&mut self, changed: bool) {
        #[cfg(feature = "a11y")]
        {
            // the page's, then each view's window's (ADR-0254)
            let views = self.views.iter_mut().filter_map(|e| e.a11y.as_mut());
            let mut later = None;
            for a in self.a11y.iter_mut().chain(views) {
                let (events, wait) = a.update(&self.doc, self.scale, changed);
                if let Some(e) = events {
                    self.deferred.push(Deferred::A11yEvents(e));
                }
                later = later.max(wait);
            }
            if let Some(wait) = later {
                self.deferred.push(Deferred::A11yLater(wait));
            }
        }
    }

    /// What follows every pump: the title, the timers, the input method.
    fn after_pump(&mut self, view: &RwgView) {
        // the window follows the document's title (ADR-0216)
        if let Some(title) = self.doc.take_title_change() {
            self.deferred.push(Deferred::Title(title));
        }
        // Both hosts apply the used CSS scheme, with explicit title-mode
        // overrides, after restyle has settled (ADR-0300).
        let used = self.doc.dark_scheme();
        let dark = self.chrome.map_or(used, |m| m.frame_dark_scheme(used));
        if self.frame_dark != Some(dark) {
            self.frame_dark = Some(dark);
            self.deferred.push(Deferred::DarkFrame(dark));
        }
        self.sync_animation_timer(view);
        self.sync_caret_timer(view);
        // a caption button of the page's own title bar
        if let Some(cmd) = self.doc.take_pending_chrome_command() {
            self.deferred.push(Deferred::Chrome(cmd));
        }
        // views to show in windows of their own, or to close
        for req in self.doc.take_view_requests() {
            self.deferred.push(Deferred::View(req));
        }
        let ops = self.ime.after_pump(&mut self.doc);
        if ops != Default::default() {
            self.deferred.push(Deferred::Ime(ops));
        }
        self.secure.set(self.key && self.ime.password());
    }

    /// Draw the display list - inside `damage` (DIP) only, or all of it -
    /// and hand the view the picture.
    fn present(&mut self, view: &RwgView, damage: Option<Rect>) {
        let size = self.doc.viewport();
        if size.w < 1.0 || size.h < 1.0 {
            return;
        }
        let fresh = match &mut self.renderer {
            Some(r) if r.size() == size => false,
            Some(r) => {
                r.resize(size, self.scale);
                true
            }
            None => {
                // in the display's colour space: shown as it is (ADR-0250)
                let target = view
                    .window()
                    .and_then(|w| w.colorSpace())
                    .and_then(|c| c.CGColorSpace())
                    .map(|c| objc2_core_foundation::Type::retain(&*c));
                self.renderer = Renderer::new_in(size, self.scale, target);
                true
            }
        };
        let Some(r) = &mut self.renderer else {
            return;
        };
        // a new bitmap has nothing to keep: drawn whole. A damage rect
        // grows a px, so antialiased edges on it are redrawn too
        let clip = if fresh {
            None
        } else {
            damage.map(|d| Rect::from_ltrb(d.x - 1.0, d.y - 1.0, d.right() + 1.0, d.bottom() + 1.0))
        };
        // a `type=system` title bar: the system's material shows through
        // its strip, the native buttons' height at least (ADR-0247)
        let punch =
            matches!(self.chrome, Some(rwg_engine::TitleChromeMode::System(_))).then(|| {
                let h = self.doc.title_chrome_content_height().unwrap_or(0.0);
                let key = rwg_dom::html::title_of(&self.doc.dom(), self.doc.document())
                    .map(rwg_dom::node_key);
                (Rect::new(0.0, 0.0, size.w, h), key)
            });
        // the traffic lights centred in a strip taller than the system's
        // title bar, and back once it isn't (ADR-0272)
        if let Some((strip, _)) = punch {
            let h = strip.h;
            let want = (h > self.title_bar + 0.5 || self.traffic_lights_at.is_some())
                .then_some(h.max(self.title_bar));
            if want.is_some() && want != self.traffic_lights_at {
                self.traffic_lights_at = want;
                self.deferred
                    .push(Deferred::TrafficLights(h.max(self.title_bar)));
            }
        }
        // the material views follow the strip and the boxes that show one
        // (ADR-0271), reshaped only when those change
        let title = punch.zip(self.title_material).map(|((r, _), m)| (r, m));
        let wanted = crate::materials::Wanted::of(size, title, self.doc.display_list());
        if self.materials.as_ref() != Some(&wanted) {
            let masks = wanted.masks(&self.doc.diagnostics());
            self.materials = Some(wanted);
            self.deferred
                .push(Deferred::Materials(masks, size, self.scale));
        }
        let t = std::time::Instant::now();
        r.render(self.doc.background(), self.doc.display_list(), clip, punch);
        if std::env::var_os("RWG_MAC_DEBUG").is_some() {
            eprintln!(
                "rwg-mac: render {:?} in {:?}, {}",
                clip.map_or("FULL".to_string(), |c| format!("{c:?}")),
                t.elapsed(),
                r.layer_report()
            );
        }
        self.image = r.image();
        view.show(self.image.as_deref());
        #[cfg(feature = "vsync")]
        if self.image.is_some() {
            self.doc.frame_rendered(self.clock.pacing);
        }
    }

    /// The renderer at a new scale or colour space (another screen): the
    /// next frame is drawn whole.
    pub(crate) fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
        self.renderer = None;
    }

    /// The viewport at the view's new size (DIP).
    pub(crate) fn resize(&mut self, size: Size) {
        if size.w >= 1.0 && size.h >= 1.0 {
            self.doc.set_viewport(size);
        }
    }

    /// Run a repeating timer every frame while the document animates
    /// (ADR-0094), or until its next script timer (ADR-0099); each tick
    /// pumps a frame, and the last one stops it.
    pub(crate) fn sync_animation_timer(&mut self, view: &RwgView) {
        #[cfg(feature = "vsync")]
        let continuous = self.clock.sync(view, self.window, &self.doc);
        #[cfg(not(feature = "vsync"))]
        let continuous = self.doc.animating();
        let want = if continuous {
            Some(ANIMATION_FRAME_MS)
        } else {
            self.doc
                .next_timer_in()
                .map(|ms| (ms.ceil() as u32).clamp(1, u32::MAX / 2))
        };
        if want == self.animation.as_ref().map(|t| t.ms) {
            return;
        }
        self.animation = want.map(|ms| Timer {
            timer: repeating(view, ms, |s, v| {
                #[cfg(feature = "vsync")]
                if s.clock.pacing == rwg_engine::FramePacing::Timer {
                    s.doc.begin_animation_frame();
                }
                s.pump_and_present(v);
            }),
            ms,
        });
    }

    /// Run a timer at the focused field's blink interval while it has a
    /// blinking caret (ADR-0144); a new one after a key keeps the caret on
    /// a whole interval.
    fn sync_caret_timer(&mut self, view: &RwgView) {
        let want = self
            .doc
            .caret_blink()
            .map(|b| (b.interval.as_millis() as u32).max(1));
        if want == self.caret.as_ref().map(|t| t.ms) {
            return;
        }
        self.caret = want.map(|ms| Timer {
            timer: repeating(view, ms, |s, v| {
                if s.doc.blink_caret() {
                    s.pump_and_present(v);
                }
            }),
            ms,
        });
    }

    /// Where `node` shows on the screen (AppKit's space, y up): in the
    /// page, or in the view window it's in.
    pub(crate) fn view_screen_rect(
        &self,
        page: &RwgView,
        node: rwg_dom::NodeId,
    ) -> Option<objc2_foundation::NSRect> {
        let r = self.doc.viewport_rect_of(node)?;
        // the innermost view holding it
        let dom = self.doc.dom();
        let mut at = Some(node);
        let mut view = None;
        while let Some(n) = at {
            if let Some(e) = self.views.iter().find(|e| e.root == n) {
                view = Some(e.view.clone());
                break;
            }
            at = dom.parent(n);
        }
        drop(dom);
        let shown_in: &RwgView = view.as_deref().unwrap_or(page);
        let rect = objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(r.x as f64, r.y as f64),
            objc2_foundation::NSSize::new(r.w as f64, r.h as f64),
        );
        let in_window = shown_in.convertRect_toView(rect, None);
        Some(shown_in.window()?.convertRectToScreen(in_window))
    }

    #[cfg(feature = "vsync")]
    pub(crate) fn frame_tick(&mut self, view: &RwgView) {
        self.doc.begin_animation_frame();
        self.pump_and_present(view);
    }

    /// The window is going: its timers stop.
    pub(crate) fn stop_timers(&mut self) {
        #[cfg(feature = "vsync")]
        self.clock.stop();
        self.animation = None;
        self.caret = None;
    }
}

/// A timer every `ms` that runs `tick` on `view`'s state - in every run
/// loop mode, so it keeps going while a window is resized or a menu is
/// open. It holds the view weakly: a closed window's timer does nothing.
fn repeating(
    view: &RwgView,
    ms: u32,
    tick: impl Fn(&mut WindowState, &RwgView) + 'static,
) -> Retained<NSTimer> {
    let weak = Weak::from_retained(&view.retain());
    let block = RcBlock::new(move |_: NonNull<NSTimer>| {
        if let Some(v) = weak.load() {
            v.with_state(|s, v| tick(s, v));
        }
    });
    // SAFETY: a block that lives as long as the timer (it retains it);
    // the timer is added to the main run loop, the thread this runs on
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(ms as f64 / 1000.0, true, &block);
        NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        timer
    }
}

/// `image` as the object a layer's `contents` takes.
pub(crate) fn as_contents(image: &CGImage) -> &objc2::runtime::AnyObject {
    let cf: &CFType = image;
    cf.as_ref()
}
