//! CSS transitions (ADR-0093, ADR-0094): the engine's animation core.
//!
//! The model is Web Animations', trimmed to what transitions need:
//! - a clock ([`Animations::now`]) the pump advances once per frame;
//! - per element, the running transitions and the *base* style - the one
//!   the cascade produced;
//! - an *animated* style - the base with the transitions' current values
//!   laid over it - which is what goes into the element's slot in
//!   `DocInner::styles`. Layout, paint and hit-testing read that slot and
//!   know nothing about animation.
//!
//! A restyle hands every element's before / after styles to
//! [`DocInner::update_transitions`], which applies the CSS Transitions
//! rules: start, keep, reverse (with the reversing shortening factor),
//! cancel. [`DocInner::tick_animations`] advances the clock: it rebuilds
//! the animated styles, fires `transitionstart` / `transitionend`, and
//! drops what finished.
//!
//! A property that inherits (`color`) restyles the element's subtree each
//! frame, so descendants take the animated value; the rest only repaint.

use rwg_value::names::ident;
use std::rc::Rc;

use rwg_css::ComputedStyle;
use rwg_css::transition::Easing;
use rwg_dom::{NodeId, NodeMap};
use rwg_value::Color;

use crate::EventKind;

use crate::DocInner;

mod keyframes;
mod value;

pub(crate) use keyframes::*;
pub(crate) use value::*;

/// One running transition (CSS Transitions' terms).
#[derive(Clone, Debug)]
pub(crate) struct Running {
    pub(crate) prop: AnimProp,
    pub(crate) from: AnimValue,
    pub(crate) to: AnimValue,
    /// ms on the animation clock; the delay is already added
    pub(crate) start: f64,
    pub(crate) end: f64,
    pub(crate) timing: Easing,
    /// the value a reversal would go back to, and how much of the full
    /// duration it takes (the reversing shortening factor)
    pub(crate) reversing_start: AnimValue,
    pub(crate) reversing_factor: f32,
    /// the delay as declared (for the events' `elapsedTime`)
    pub(crate) delay: f32,
    /// `transitionstart` fired
    pub(crate) started: bool,
    /// heading to `auto` (ADR-0109): the target is the declared keyword,
    /// and `to` its measured size once known
    pub(crate) to_auto: bool,
    /// `to` isn't measured yet: the frame lays the element out at `auto`
    /// first, then [`DocInner::measure_auto_ends`] fills it in
    pub(crate) measure_to: bool,
}

impl Running {
    fn new(
        prop: AnimProp,
        from: AnimValue,
        to: AnimValue,
        now: f64,
        p: &rwg_css::transition::TransitionParams<'_>,
    ) -> Self {
        let start = now + p.delay as f64;
        Running {
            prop,
            reversing_start: from.clone(),
            from,
            to,
            start,
            end: start + p.duration.max(0.0) as f64,
            timing: p.timing.clone(),
            reversing_factor: 1.0,
            delay: p.delay,
            started: false,
            to_auto: false,
            measure_to: false,
        }
    }

    /// Input progress at `now`, `0..=1`.
    fn progress(&self, now: f64) -> f32 {
        if now <= self.start {
            0.0
        } else if self.end <= self.start || now >= self.end {
            1.0
        } else {
            ((now - self.start) / (self.end - self.start)) as f32
        }
    }

    /// The value at `now`: the start value during the delay, the end value
    /// once done.
    pub(crate) fn value_at(&self, now: f64) -> AnimValue {
        self.from
            .lerp(&self.to, self.timing.eval(self.progress(now)))
    }

    /// `elapsedTime` for an event at `now`, seconds.
    fn elapsed(&self, now: f64) -> f32 {
        let active = (self.end - self.start) as f32;
        (((now - self.start) as f32).max(0.0)).min(active) / 1000.0
    }

    /// When it next needs a frame after `after` (ADR-0145): its start
    /// (`transitionstart`), the next point its value changes, its end.
    fn next_change(&self, after: f64) -> f64 {
        if after < self.start {
            return self.start;
        }
        if after >= self.end || self.measure_to {
            return after;
        }
        let p = self.progress(after);
        match segment_change(&self.timing, &self.from, &self.to, p, true) {
            Some(x) => (self.start + x as f64 * (self.end - self.start)).max(after),
            None => self.end,
        }
    }
}

/// Where a stretch eased by `e` from `a` to `b`, at local progress `local`
/// (`0..=1`) and moving `up` (or down), next changes value (ADR-0145):
/// `Some(local)` itself when it changes all the time, a later point for
/// steps and for a discrete flip, `None` when it holds to the stretch's
/// end.
fn segment_change(e: &Easing, a: &AnimValue, b: &AnimValue, local: f32, up: bool) -> Option<f32> {
    if a == b {
        return None;
    }
    if let Easing::Steps(n, _) = e {
        // `steps()` changes only at multiples of 1/n
        let n = (*n).max(1) as f32;
        let k = (local * n).floor();
        return if up {
            Some((k + 1.0) / n).filter(|&x| x <= 1.0)
        } else {
            let x = if local > k / n { k / n } else { (k - 1.0) / n };
            Some(x).filter(|&x| x > 0.0)
        };
    }
    if a.interpolates_to(b) || !monotone(e) {
        return Some(local);
    }
    // a discrete pair flips where the curve crosses 0.5
    let flipped = |x: f32| e.eval(x) >= 0.5;
    if flipped(local) == up {
        return None;
    }
    let (mut lo, mut hi) = if up { (local, 1.0) } else { (0.0, local) };
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if flipped(mid) {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    Some(hi)
}

/// Whether `e` never goes back down: a discrete flip happens once.
fn monotone(e: &Easing) -> bool {
    match e {
        Easing::Linear => true,
        Easing::CubicBezier(_, y1, _, y2) => (0.0..=1.0).contains(y1) && (0.0..=1.0).contains(y2),
        Easing::Points(p) => p.windows(2).all(|w| w[0].0 <= w[1].0),
        _ => false,
    }
}

/// One element's transitions and CSS animations.
pub(crate) struct ElementAnims {
    /// the cascaded style, without the transitions and animations
    pub(crate) base: Rc<ComputedStyle>,
    pub(crate) running: Vec<Running>,
    /// `animation-name`'s animations, in list order (ADR-0097)
    pub(crate) css: Vec<CssAnim>,
    /// `el.animate()`'s animations (ADR-0102): not tied to the style, so a
    /// restyle keeps them
    #[cfg(feature = "script")]
    pub(crate) scripted: Vec<CssAnim>,
    /// an overlay scrollbar shown by a scroll at this time (ADR-0100)
    pub(crate) bar: Option<f64>,
    /// the overlay bar's thumb widening or narrowing (ADR-0112)
    pub(crate) bar_width: Option<BarWidth>,
    /// the time its style was last laid over (ADR-0145): what it shows
    /// holds until [`wake`](Self::wake)
    pub(crate) at: f64,
}

impl ElementAnims {
    fn animations(&self) -> impl Iterator<Item = &CssAnim> {
        let iter = self.css.iter();
        #[cfg(feature = "script")]
        let iter = iter.chain(&self.scripted);
        iter
    }

    fn animations_mut(&mut self) -> impl Iterator<Item = &mut CssAnim> {
        let iter = self.css.iter_mut();
        #[cfg(feature = "script")]
        let iter = iter.chain(&mut self.scripted);
        iter
    }

    /// When it next needs a frame (ADR-0145): at or before its
    /// [`at`](Self::at) while something changes every frame; later while it
    /// holds - a `steps()` step, a delay, a plateau between equal
    /// keyframes, an overlay bar waiting to fade; `None` when nothing will
    /// change (finished animations holding their fill, a paused one).
    fn wake(&self) -> Option<f64> {
        self.wakes().min_by(|a, b| a.total_cmp(b))
    }

    /// Every time it needs a frame for, [`wake`](Self::wake) being the
    /// first: a host asleep wakes for the first one in the future.
    fn wakes(&self) -> impl Iterator<Item = f64> + '_ {
        let after = self.at;
        let bar = self.bar.and_then(|t| {
            let fade = t + BAR_HOLD;
            if !fade.is_finite() {
                None
            } else if after < fade {
                Some(fade)
            } else {
                bar_fading(t, after).then_some(after)
            }
        });
        let widening = self.bar_width.filter(|w| !w.settled).map(|_| after);
        self.running
            .iter()
            .map(move |r| r.next_change(after))
            .chain(self.animations().filter_map(move |a| a.next_change(after)))
            .chain(bar)
            .chain(widening)
    }

    /// Whether a frame at `now` must lay its style over again: it
    /// [`wake`](Self::wake)s by then, or the clock went back (a host's
    /// manual clock may).
    fn due(&self, now: f64) -> bool {
        now < self.at || self.wake().is_some_and(|w| w <= now)
    }

    fn empty(&self) -> bool {
        self.running.is_empty()
            && self.animations().next().is_none()
            && self.bar.is_none()
            && self.bar_width.is_none()
    }
}

/// How long an overlay scrollbar stays after a scroll, then how long it
/// takes to fade (ADR-0100), ms.
pub(crate) const BAR_HOLD: f64 = 1000.0;
pub(crate) const BAR_FADE: f64 = 300.0;
/// The scroll containers a frame's `scroll` / `scrollend` go to - a
/// few at most, kept off the heap (ADR-0110).
pub(crate) type ScrollNodes = smallvec::SmallVec<[NodeId; 4]>;

/// How long a scroll container must not move, ms, before `scrollend`
/// when nothing else says the scroll is over (keys, a touchpad, an
/// instant script scroll) - ADR-0110.
pub(crate) const SCROLLEND_QUIET: f64 = 100.0;

/// How long an overlay bar takes to widen or narrow, ms (ADR-0112).
pub(crate) const BAR_WIDEN_MS: f64 = 150.0;

/// An overlay bar's thumb width going from `from` to `to` (0 thin, 1
/// full) from `t0`, ease-out over [`BAR_WIDEN_MS`] (ADR-0112).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BarWidth {
    pub(crate) t0: f64,
    pub(crate) from: f32,
    pub(crate) to: f32,
    /// the frame that drew `to` ran: no more frames for it
    pub(crate) settled: bool,
}

impl BarWidth {
    pub(crate) fn at(&self, now: f64) -> f32 {
        let t = ((now - self.t0) / BAR_WIDEN_MS).clamp(0.0, 1.0) as f32;
        self.from + (self.to - self.from) * Easing::EASE_OUT.eval(t)
    }

    /// At `to` by `now`.
    fn arrived(&self, now: f64) -> bool {
        now - self.t0 >= BAR_WIDEN_MS
    }

    /// A frame drew it at `now`: settled once that drew `to`. `None` when
    /// it's thin again - nothing left to keep.
    fn after_frame(mut self, now: f64) -> Option<BarWidth> {
        if self.arrived(now) {
            self.settled = true;
            if self.to == 0.0 {
                return None;
            }
        }
        Some(self)
    }

    /// Heading to `to` from wherever `w` is at `now`.
    fn toward(w: Option<BarWidth>, to: f32, now: f64) -> BarWidth {
        BarWidth {
            t0: now,
            from: w.map_or(0.0, |w| w.at(now)),
            to,
            settled: false,
        }
    }
}

/// The clock of a bar the pointer is on or drags (ADR-0105): it never
/// reaches its fade. Letting go sets the clock to the time it happened.
pub(crate) const BAR_HELD: f64 = f64::INFINITY;

/// An overlay bar's visibility, 0..=1, `at` ms after the scroll at `t`.
pub(crate) fn bar_alpha(t: f64, now: f64) -> f32 {
    let since = now - t;
    if since < BAR_HOLD {
        1.0
    } else {
        (1.0 - (since - BAR_HOLD) / BAR_FADE).clamp(0.0, 1.0) as f32
    }
}

/// Past the hold: a frame is due, up to and including the one that hides
/// it (the bar is forgotten then).
fn bar_fading(t: f64, now: f64) -> bool {
    now - t >= BAR_HOLD
}

/// What an event is about: a transitioned property or a named animation.
#[derive(Clone, Debug)]
pub(crate) enum EventSubject {
    Property(&'static str),
    Animation(Rc<str>),
}

/// A transition or animation event to dispatch once the pump lets go of
/// the document.
#[derive(Clone, Debug)]
pub(crate) struct AnimEvent {
    pub(crate) node: NodeId,
    pub(crate) kind: EventKind,
    pub(crate) subject: EventSubject,
    /// seconds
    pub(crate) elapsed: f32,
}

/// Where the animation clock's time comes from.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Clock {
    /// wall time since the document was created
    Real(std::time::Instant),
    /// set by the host or a test ([`crate::Document::set_animation_time`])
    Manual(f64),
}

/// Only an allocated text cache needs a host wake. A single sparse edit
/// records a deadline for the next edit without scheduling a timer.
#[derive(Default)]
pub(crate) enum LabelActivity {
    #[default]
    Cold,
    Primed(f64),
    Retained(f64),
}

impl LabelActivity {
    pub(crate) fn deadline(&self) -> Option<f64> {
        match *self {
            Self::Retained(until) => Some(until),
            _ => None,
        }
    }
}

/// The document's transitions and CSS animations (ADR-0094, ADR-0097).
pub(crate) struct Animations {
    pub(crate) clock: Clock,
    pub(crate) labels: LabelActivity,
    /// the frame's time, ms - set by [`DocInner::tick_animations`]
    pub(crate) now: f64,
    pub(crate) elements: NodeMap<ElementAnims>,
    pub(crate) events: Vec<AnimEvent>,
    /// running view transitions (ADR-0098)
    pub(crate) views: Vec<crate::view_transition::ViewTransition>,
    /// scripts' `setTimeout` / `setInterval` / `requestAnimationFrame`
    /// (ADR-0099)
    #[cfg(feature = "script")]
    pub(crate) timers: ScriptTimers,
    /// the page's overlay scrollbar, shown by a scroll at this time
    /// (ADR-0100)
    pub(crate) page_bar: Option<f64>,
    /// the page's overlay bar thumb widening or narrowing (ADR-0112)
    pub(crate) page_bar_width: Option<BarWidth>,
    /// the scroller whose overlay bar the pointer is on or drags (the
    /// document node for the page's) - its clock is [`BAR_HELD`]
    /// (ADR-0105)
    pub(crate) bar_held: Option<NodeId>,
    /// smooth scrolls in flight, per scroll container (the document node
    /// for the page) - ADR-0101
    pub(crate) scrolls: NodeMap<ScrollAnim>,
    /// the scroll containers whose offset changed since the last `scroll`
    /// events (ADR-0110)
    pub(crate) scrolled: Vec<NodeId>,
    /// the ones that moved and haven't had their `scrollend`: when it's
    /// due, ms (ADR-0110)
    pub(crate) scroll_ends: NodeMap<f64>,
    /// the scroll container whose thumb the host drags - no `scrollend`
    /// until the drag ends
    pub(crate) scroll_drag: Option<NodeId>,
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub(crate) thumb: Option<crate::scroll::Thumb>,
    /// [`DocInner::tick_animations`]' list of the elements it advances,
    /// kept to reuse its allocation
    pub(crate) tick_nodes: Vec<NodeId>,
    /// the last `el.animate()` id handed out (ADR-0102)
    #[cfg(feature = "script")]
    pub(crate) last_script_anim: u64,
    /// `el.animate()` animations that finished this frame, for the script
    #[cfg(feature = "script")]
    pub(crate) script_finished: Vec<u64>,
    /// a behavior's frame hook asked for another frame
    /// ([`BehaviorFrameCtx::request_frame`](crate::BehaviorFrameCtx::request_frame),
    /// ADR-0149); cleared as each frame starts
    pub(crate) frame_wanted: bool,
}

/// How long a smooth scroll takes, ms (ADR-0101).
pub(crate) const SMOOTH_SCROLL_MS: f64 = 250.0;

/// A mouse wheel notch's smooth scroll, ms (ADR-0111): short, so a
/// fast spin keeps up - each notch adds to where the scroll is headed.
pub(crate) const WHEEL_SCROLL_MS: f64 = 150.0;

/// A smooth scroll in flight.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollAnim {
    pub(crate) from: rwg_geom::Point,
    pub(crate) to: rwg_geom::Point,
    pub(crate) start: f64,
    /// how long it takes, ms
    pub(crate) ms: f64,
}

impl ScrollAnim {
    /// The offset at `now`, and whether it's there.
    pub(crate) fn at(&self, now: f64) -> (rwg_geom::Point, bool) {
        let t = ((now - self.start) / self.ms).clamp(0.0, 1.0) as f32;
        let e = Easing::EASE_OUT.eval(t);
        let p = rwg_geom::Point::new(
            self.from.x + (self.to.x - self.from.x) * e,
            self.from.y + (self.to.y - self.from.y) * e,
        );
        (p, t >= 1.0)
    }
}

/// Scripts' timers on the animation clock (ADR-0099). The callbacks live
/// on the script side; this keeps when each is due.
#[derive(Default)]
#[cfg(feature = "script")]
pub(crate) struct ScriptTimers {
    next_id: u64,
    /// `(id, due ms, interval ms for setInterval)`
    list: Vec<(u64, f64, Option<f64>)>,
    /// a `requestAnimationFrame` callback waits for the next frame
    pub(crate) frame_requested: bool,
}

#[cfg(feature = "script")]
impl ScriptTimers {
    /// A new timer due `delay` ms after `now`; `repeat` re-arms it every
    /// `delay` ms (at least 1).
    pub(crate) fn add(&mut self, now: f64, delay: f64, repeat: bool) -> u64 {
        self.next_id += 1;
        let delay = delay.max(0.0);
        let interval = repeat.then_some(delay.max(1.0));
        self.list.push((self.next_id, now + delay, interval));
        self.next_id
    }

    pub(crate) fn clear(&mut self, id: u64) {
        self.list.retain(|t| t.0 != id);
    }

    /// The ids due at `now`, earliest first; an interval re-arms (once -
    /// missed beats aren't replayed), a timeout goes.
    pub(crate) fn take_due(&mut self, now: f64) -> Vec<u64> {
        let mut due: Vec<(f64, u64)> = Vec::new();
        self.list.retain_mut(|(id, at, every)| {
            if *at > now {
                return true;
            }
            due.push((*at, *id));
            match every {
                Some(i) => {
                    // the next beat; a missed one isn't replayed
                    *at += *i;
                    if *at <= now {
                        *at = now + *i;
                    }
                    true
                }
                None => false,
            }
        });
        due.sort_by(|a, b| a.0.total_cmp(&b.0));
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// When the earliest timer is due, ms on the animation clock.
    pub(crate) fn next_due(&self) -> Option<f64> {
        self.list.iter().map(|t| t.1).min_by(|a, b| a.total_cmp(b))
    }
}

impl Default for Animations {
    fn default() -> Self {
        Animations {
            clock: Clock::Real(std::time::Instant::now()),
            labels: LabelActivity::Cold,
            now: 0.0,
            elements: NodeMap::default(),
            events: Vec::new(),
            views: Vec::new(),
            #[cfg(feature = "script")]
            timers: ScriptTimers::default(),
            page_bar: None,
            page_bar_width: None,
            bar_held: None,
            scrolls: NodeMap::default(),
            tick_nodes: Vec::new(),
            scrolled: Vec::new(),
            scroll_ends: NodeMap::default(),
            scroll_drag: None,
            #[cfg(any(feature = "table", feature = "vtree"))]
            thumb: None,
            #[cfg(feature = "script")]
            last_script_anim: 0,
            #[cfg(feature = "script")]
            script_finished: Vec::new(),
            frame_wanted: false,
        }
    }
}

impl Animations {
    fn read_clock(&self) -> f64 {
        match self.clock {
            Clock::Real(t0) => t0.elapsed().as_secs_f64() * 1000.0,
            Clock::Manual(t) => t,
        }
    }

    /// Anything a next frame would change: a transition running or in its
    /// delay, an animation not finished, a view transition.
    pub(crate) fn active(&self) -> bool {
        let now = self.read_clock();
        #[cfg(feature = "script")]
        let frame_requested = self.timers.frame_requested;
        #[cfg(not(feature = "script"))]
        let frame_requested = false;
        !self.views.is_empty()
            || frame_requested
            || self.frame_wanted
            || self.page_bar.is_some_and(|t| bar_fading(t, now))
            || self.page_bar_width.is_some_and(|w| !w.settled)
            || !self.scrolls.is_empty()
            || self.elements.values().any(|e| e.due(now))
    }

    /// How long until a script timer is due, an overlay scrollbar starts
    /// fading or a sleeping animation changes (a `steps()` step, the end
    /// of a delay or of a plateau, ADR-0145), ms (0 when one already is) -
    /// the host should wake by then.
    pub(crate) fn next_timer_in(&self) -> Option<f64> {
        let now = self.read_clock();
        let bars = self
            .page_bar
            .into_iter()
            .map(|t| t + BAR_HOLD)
            .chain(self.elements.values().flat_map(ElementAnims::wakes))
            .filter(|&due| due > now && due.is_finite());
        // a quiet scroll's `scrollend` (ADR-0110)
        let ends = self.scroll_ends.values().copied().filter(|&due| due > now);
        #[cfg(feature = "script")]
        let timers = self.timers.next_due();
        #[cfg(not(feature = "script"))]
        let timers: Option<f64> = None;
        let wakes = timers.into_iter();
        #[cfg(any(feature = "table", feature = "vtree"))]
        let wakes = wakes.chain(self.thumb.map(|t| t.due));
        wakes
            .chain(self.labels.deadline())
            .chain(bars)
            .chain(ends)
            .min_by(|a, b| a.total_cmp(b))
            .map(|due| (due - now).max(0.0))
    }

    /// The page's overlay scrollbar visibility now, 0..=1 (ADR-0100).
    pub(crate) fn page_bar_alpha(&self) -> f32 {
        self.page_bar
            .map_or(0.0, |t| bar_alpha(t, self.read_clock()))
    }

    /// The time something started now should count from: the clock as it
    /// reads, which the next frame will see.
    pub(crate) fn now_or_clock(&self) -> f64 {
        self.read_clock()
    }

    /// Drop everything (a new document).
    pub(crate) fn clear(&mut self) {
        self.labels = LabelActivity::Cold;
        self.elements.clear();
        self.events.clear();
        self.views.clear();
        #[cfg(feature = "script")]
        {
            self.timers = ScriptTimers::default();
        }
        self.page_bar = None;
        self.page_bar_width = None;
        self.bar_held = None;
        self.scrolls.clear();
        self.scrolled.clear();
        self.scroll_ends.clear();
        self.scroll_drag = None;
        #[cfg(any(feature = "table", feature = "vtree"))]
        {
            self.thumb = None;
        }
        #[cfg(feature = "script")]
        self.script_finished.clear();
    }

    /// The element's style at `now`: `base`, its animations' values over
    /// it (later ones winning), then its transitions'.
    fn animated(e: &ElementAnims, now: f64) -> Rc<ComputedStyle> {
        let mut cs = (*e.base).clone();
        Animations::lay_over(e, now, &mut cs);
        Rc::new(cs)
    }

    /// [`animated`](Self::animated) into an existing style - last frame's,
    /// when nothing else holds it (ADR-0106).
    fn animate_into(e: &ElementAnims, now: f64, cs: &mut ComputedStyle) {
        cs.clone_from(&e.base);
        Animations::lay_over(e, now, cs);
    }

    /// The element's animations' and transitions' values at `now`, over
    /// `cs`.
    fn lay_over(e: &ElementAnims, now: f64, cs: &mut ComputedStyle) {
        for a in e.animations() {
            a.apply(cs, now);
        }
        // one heading to an unmeasured `auto` leaves the `auto` in place,
        // for the layout that measures it (ADR-0109)
        for r in e.running.iter().filter(|r| !r.measure_to) {
            r.prop.set(cs, r.value_at(now));
        }
        if let Some(t) = e.bar {
            cs.rare_mut().overlay_bar_alpha = bar_alpha(t, now);
        }
        if let Some(w) = e.bar_width {
            cs.rare_mut().overlay_bar_wide = w.at(now);
        }
        // `currentcolor` follows an animating `color` (ADR-0116), except
        // where an animation drives that colour itself
        use rwg_css::properties::current_color as cc;
        if cs.current_color & (cc::BORDERS | cc::BACKGROUND) != 0 {
            let (mut moves, mut keep) = (false, 0u8);
            let props = e
                .animations()
                .flat_map(|a| a.props())
                .chain(e.running.iter().map(|r| r.prop));
            for p in props {
                match p {
                    AnimProp::Color => moves = true,
                    AnimProp::BorderTopColor => keep |= cc::BORDER_TOP,
                    AnimProp::BorderRightColor => keep |= cc::BORDER_RIGHT,
                    AnimProp::BorderBottomColor => keep |= cc::BORDER_BOTTOM,
                    AnimProp::BorderLeftColor => keep |= cc::BORDER_LEFT,
                    AnimProp::BackgroundColor => keep |= cc::BACKGROUND,
                    _ => {}
                }
            }
            if moves {
                cs.apply_current_color(keep);
            }
        }
    }

    fn event(&mut self, node: NodeId, kind: EventKind, r: &Running, elapsed: f32) {
        self.events.push(AnimEvent {
            node,
            kind,
            subject: EventSubject::Property(r.prop.names()[0]),
            elapsed,
        });
    }

    fn anim_event(&mut self, node: NodeId, kind: EventKind, a: &CssAnim, elapsed: f64) {
        self.events.push(AnimEvent {
            node,
            kind,
            subject: EventSubject::Animation(a.name.clone()),
            elapsed: (elapsed / 1000.0) as f32,
        });
    }
}

/// `elapsedTime` of `transitionrun` / `transitionstart`: how far in a
/// negative delay starts it.
fn start_elapsed(r: &Running) -> f32 {
    ((-r.delay).max(0.0)).min((r.end - r.start) as f32) / 1000.0
}

/// What a restyle hands [`Animations::update`] besides the two styles.
pub(crate) struct UpdateCtx<'a> {
    pub(crate) stylist: &'a rwg_css::cascade::Stylist,
    /// the parent's font size (a keyframe's `em` font-size)
    pub(crate) parent_fs: f32,
}

impl Animations {
    /// Nothing to do for `n` with style `after`: it declares no transition
    /// or animation and has nothing running or held - the restyle's fast
    /// path. Per element, so a finished animation elsewhere doesn't turn
    /// it off for the whole document (ADR-0106).
    #[inline]
    pub(crate) fn idle(&self, n: NodeId, after: &ComputedStyle) -> bool {
        (self.elements.is_empty() || !self.elements.contains_key(&n))
            && after.transition().is_none()
            && after.animation().is_none()
    }

    /// A restyle produced `after` for `n`, which had `before` (its animated
    /// style if it was animating; `None` for an element new to the tree).
    /// Start, keep or cancel its CSS animations by name (ADR-0097); start,
    /// keep, reverse or cancel its transitions (CSS Transitions section 3), except
    /// for the properties an animation drives. Returns the style to store:
    /// `after`, or `after` with the current values laid over it. (On
    /// `Animations`, not `DocInner`: a restyle calls it while it walks
    /// `dom`.)
    pub(crate) fn update(
        &mut self,
        n: NodeId,
        before: Option<&Rc<ComputedStyle>>,
        after: Rc<ComputedStyle>,
        ctx: &UpdateCtx<'_>,
    ) -> Rc<ComputedStyle> {
        let anims = self;
        // the common case: nothing declared, nothing running
        if after.transition().is_none()
            && after.animation().is_none()
            && !anims.elements.contains_key(&n)
        {
            return after;
        }
        let old = anims.elements.remove(&n);
        #[cfg(feature = "script")]
        let (old, mut scripted) = {
            let mut old = old;
            let scripted = old
                .as_mut()
                .map(|e| std::mem::take(&mut e.scripted))
                .unwrap_or_default();
            (old, scripted)
        };
        let (mut running, old_css, bar, bar_width) = old
            .map(|e| (e.running, e.css, e.bar, e.bar_width))
            .unwrap_or_default();
        #[cfg(feature = "script")]
        for a in &mut scripted {
            if !Rc::ptr_eq(&a.built_from, &after) {
                a.tracks = build_tracks(&a.keyframes, &after, ctx.stylist, ctx.parent_fs);
                a.built_from = after.clone();
            }
        }
        let now = anims.now;
        let hidden = |cs: &ComputedStyle| cs.display == rwg_css::properties::Display::None;

        // --- CSS animations: matched by name ---------------------------------
        let mut css: Vec<CssAnim> = Vec::new();
        let mut old_css: Vec<Option<CssAnim>> = old_css.into_iter().map(Some).collect();
        if !hidden(&after)
            && let Some(list) = after.animation()
        {
            for i in 0..list.name.len() {
                let Some(p) = list.get(i) else { continue };
                let Some(keyframes) = ctx.stylist.keyframes(p.name) else {
                    continue; // no such @keyframes: no effect, no events
                };
                let kept = old_css
                    .iter_mut()
                    .find(|a| a.as_ref().is_some_and(|a| &*a.name == p.name))
                    .and_then(Option::take);
                let mut a = match kept {
                    Some(mut a) => {
                        if !Rc::ptr_eq(&a.keyframes, &keyframes)
                            || !Rc::ptr_eq(&a.built_from, &after)
                        {
                            a.tracks = build_tracks(&keyframes, &after, ctx.stylist, ctx.parent_fs);
                            a.keyframes = keyframes;
                            a.built_from = after.clone();
                        }
                        a
                    }
                    None => CssAnim {
                        #[cfg(feature = "script")]
                        script_id: 0,
                        name: p.name.into(),
                        tracks: build_tracks(&keyframes, &after, ctx.stylist, ctx.parent_fs),
                        keyframes,
                        built_from: after.clone(),
                        start: now,
                        paused_at: None,
                        duration: 0.0,
                        delay: 0.0,
                        iterations: 1.0,
                        direction: p.direction,
                        fill: p.fill_mode,
                        timing: p.timing.clone(),
                        started: false,
                        iteration: 0.0,
                        ended: false,
                    },
                };
                a.duration = p.duration;
                a.delay = p.delay;
                a.iterations = p.iteration_count;
                a.direction = p.direction;
                a.fill = p.fill_mode;
                a.timing = p.timing.clone();
                match (p.paused, a.paused_at) {
                    (true, None) => a.paused_at = Some(now),
                    (false, Some(at)) => {
                        a.start += now - at;
                        a.paused_at = None;
                    }
                    _ => {}
                }
                css.push(a);
            }
        }
        for a in old_css.into_iter().flatten() {
            if a.started && !a.ended {
                let e = a.local(now).max(0.0);
                anims.anim_event(n, EventKind::AnimationCancel, &a, e);
            }
        }
        let animated = css.iter();
        #[cfg(feature = "script")]
        let animated = animated.chain(&scripted);
        let animated: Vec<AnimProp> = animated.flat_map(|a| a.props()).collect();

        // --- transitions -----------------------------------------------------
        // going to `display: none` with `display` transitioning
        // (`allow-discrete`): it stays shown while its transitions run
        // (ADR-0107)
        let leaving = hidden(&after)
            && after
                .transition()
                .and_then(|t| t.get_for(AnimProp::Display.names()))
                .is_some_and(|p| p.allow_discrete && p.duration.max(0.0) + p.delay > 0.0);
        match before.filter(|b| !hidden(b) && (leaving || !hidden(&after))) {
            // no before-change style, or not rendered: nothing transitions
            None => {
                for r in running.drain(..) {
                    let e = r.elapsed(now);
                    anims.event(n, EventKind::TransitionCancel, &r, e);
                }
            }
            Some(before) => {
                let ts = after.transition();
                for prop in AnimProp::ALL {
                    if animated.contains(&prop) {
                        continue; // an animation drives it
                    }
                    anims.transition_one(n, prop, before, &after, ts, &mut running, now);
                }
            }
        }

        let e = ElementAnims {
            base: after,
            running,
            css,
            #[cfg(feature = "script")]
            scripted,
            bar,
            bar_width,
            at: now,
        };
        if e.empty() {
            return e.base;
        }
        let shown = Animations::animated(&e, now);
        anims.elements.insert(n, e);
        shown
    }

    /// The transition rules for one property (CSS Transitions section 3).
    #[allow(clippy::too_many_arguments)]
    fn transition_one(
        &mut self,
        n: NodeId,
        prop: AnimProp,
        before: &ComputedStyle,
        after: &ComputedStyle,
        ts: Option<&rwg_css::transition::TransitionStyle>,
        running: &mut Vec<Running>,
        now: f64,
    ) {
        let params = ts.and_then(|t| t.get_for(prop.names()));
        let new_v = prop.get(after);
        let Some(i) = running.iter().position(|r| r.prop == prop) else {
            // nothing running: start one if the value changed
            let old_v = prop.get(before);
            let auto = to_auto(prop, &old_v, &new_v, after);
            if old_v != new_v
                && let Some(p) = &params
                && (p.allow_discrete || auto || old_v.interpolates_to(&new_v))
            {
                let mut r = Running::new(prop, old_v, new_v, now, p);
                (r.to_auto, r.measure_to) = (auto, auto);
                let e = start_elapsed(&r);
                self.event(n, EventKind::TransitionRun, &r, e);
                running.push(r);
            }
            return;
        };
        // no longer listed: cancelled, the value jumps to the new one
        let Some(p) = params else {
            let old = running.remove(i);
            let e = old.elapsed(now);
            self.event(n, EventKind::TransitionCancel, &old, e);
            return;
        };
        if running[i].to == new_v || (running[i].to_auto && new_v == AUTO) {
            return; // heading there already
        }
        let old = running.remove(i);
        let current = old.value_at(now);
        let e = old.elapsed(now);
        self.event(n, EventKind::TransitionCancel, &old, e);
        let auto = to_auto(prop, &current, &new_v, after);
        if current == new_v || !(p.allow_discrete || auto || current.interpolates_to(&new_v)) {
            return; // already there, or no way to get there gradually
        }
        let mut r = Running::new(prop, current, new_v.clone(), now, &p);
        (r.to_auto, r.measure_to) = (auto, auto);
        if old.reversing_start == new_v {
            // going back: take only as long as the way out took
            let out = old.timing.eval(old.progress(now));
            let factor = (out * old.reversing_factor + (1.0 - old.reversing_factor))
                .abs()
                .clamp(0.0, 1.0);
            let delay = if p.delay >= 0.0 {
                p.delay
            } else {
                factor * p.delay
            };
            r.start = now + delay as f64;
            r.end = r.start + (p.duration.max(0.0) * factor) as f64;
            r.reversing_start = old.to.clone();
            r.reversing_factor = factor;
        }
        let e = start_elapsed(&r);
        self.event(n, EventKind::TransitionRun, &r, e);
        running.push(r);
    }
}

impl DocInner {
    /// The element's cascaded style if it's animating - what a sibling may
    /// share (its slot holds the animated one).
    pub(crate) fn base_style(&self, n: NodeId) -> Option<&Rc<ComputedStyle>> {
        self.animations.elements.get(&n).map(|e| &e.base)
    }

    /// A new frame at the clock's current time: advance every transition
    /// and animation, queue their events, and put each element's animated
    /// style in its slot - repainting it, relayouting for a layout
    /// property, or restyling its subtree for an inherited one. Whether
    /// anything animated.
    pub(crate) fn tick_animations(&mut self) -> bool {
        let now = self.animations.read_clock();
        self.animations.now = now;
        self.animations.frame_wanted = false;
        let mut any = self.tick_view_transitions(now);
        if !self.animations.scrolls.is_empty() {
            any = true;
            let scrolls: Vec<(NodeId, ScrollAnim)> = self
                .animations
                .scrolls
                .iter()
                .map(|(&n, &a)| (n, a))
                .collect();
            for (n, a) in scrolls {
                let (p, done) = a.at(now);
                self.write_scroll(n, p);
                if done {
                    self.animations.scrolls.remove(&n);
                    // a smooth scroll's end is its `scrollend` (ADR-0110)
                    self.animations.scroll_ends.insert(n, now);
                }
            }
        }
        if let Some(t) = self.animations.page_bar
            && now - t >= BAR_HOLD
        {
            // the page bar's span is re-emitted with the page scroll patch
            self.page_scroll_dirty = true;
            any = true;
            if bar_alpha(t, now) <= 0.0 {
                self.animations.page_bar = None;
            }
        }
        if let Some(w) = self.animations.page_bar_width
            && !w.settled
        {
            // widening / narrowing (ADR-0112): repainted with the patch
            self.page_scroll_dirty = true;
            any = true;
            self.animations.page_bar_width = w.after_frame(now);
        }
        if self.animations.elements.is_empty() {
            return any;
        }
        // removed from the tree: their animations go with them
        let dom = &self.dom;
        self.animations.elements.retain(|&n, _| {
            dom.get(n)
                .is_some_and(|node| node.flags.contains(rwg_dom::NodeFlags::IN_DOCUMENT))
        });
        // only the elements a frame changes; the rest (finished animations
        // holding their fill, a bar shown but not fading) stay put, and an
        // idle frame allocates nothing (ADR-0106)
        let mut nodes = std::mem::take(&mut self.animations.tick_nodes);
        nodes.clear();
        nodes.extend(
            self.animations
                .elements
                .iter()
                .filter(|(_, e)| e.due(now))
                .map(|(&n, _)| n),
        );
        for &n in &nodes {
            let Some(mut ea) = self.animations.elements.remove(&n) else {
                continue;
            };
            any = true;
            let mut inherited = false;
            let mut moves_ink = false;
            let mut layout = false;
            let mut mark = |p: AnimProp| {
                inherited |= p.inherited();
                moves_ink |= p.moves_ink();
                layout |= p.layout();
            };
            // in place: a frame allocates nothing per element here
            for r in ea.running.iter_mut() {
                mark(r.prop);
                if !r.started && now >= r.start {
                    r.started = true;
                    let e = start_elapsed(r);
                    self.animations.event(n, EventKind::TransitionStart, r, e);
                }
                if now >= r.end {
                    let e = r.elapsed(now);
                    self.animations.event(n, EventKind::TransitionEnd, r, e);
                }
            }
            ea.running.retain(|r| now < r.end);
            for a in ea.css.iter_mut() {
                a.props().for_each(&mut mark);
                let phase = a.phase(now);
                if !a.started && !matches!(phase, AnimPhase::Before) {
                    a.started = true;
                    let e = (-a.delay as f64).max(0.0).min(a.active_duration());
                    self.animations
                        .anim_event(n, EventKind::AnimationStart, a, e);
                }
                if let AnimPhase::Active(i, _) = phase
                    && i > a.iteration
                {
                    a.iteration = i;
                    let e = i * a.duration.max(0.0) as f64;
                    self.animations
                        .anim_event(n, EventKind::AnimationIteration, a, e);
                }
                if !a.ended && matches!(phase, AnimPhase::After) {
                    a.ended = true;
                    let e = a.active_duration();
                    self.animations.anim_event(n, EventKind::AnimationEnd, a, e);
                }
            }
            #[cfg(feature = "script")]
            for a in ea.scripted.iter_mut() {
                a.props().for_each(&mut mark);
                if !a.ended && matches!(a.phase(now), AnimPhase::After) {
                    a.ended = true;
                    self.animations.script_finished.push(a.script_id);
                }
            }
            // a finished one without a fill has no effect left (ADR-0102)
            #[cfg(feature = "script")]
            ea.scripted
                .retain(|a| !a.ended || a.fill.forwards() || a.paused_at.is_some());
            if ea.bar.is_some_and(|t| bar_alpha(t, now) <= 0.0) {
                ea.bar = None; // faded out
            }
            ea.bar_width = ea.bar_width.and_then(|w| w.after_frame(now));
            ea.at = now;
            if moves_ink && let Some(old) = self.styles.get(&n).cloned() {
                self.forget_old_ink(n, &old);
            }
            // last frame's style, rewritten in place when nothing else holds
            // it: no allocation per animated element per frame (ADR-0106)
            let mut last = self.styles.remove(&n);
            let style = match last.as_mut().and_then(Rc::get_mut) {
                Some(cs) if !ea.empty() => {
                    Animations::animate_into(&ea, now, cs);
                    last.expect("just matched")
                }
                _ if ea.empty() => ea.base.clone(),
                _ => Animations::animated(&ea, now),
            };
            self.styles.insert(n, style);
            if layout {
                // boxes move: a full layout and repaint this frame
                self.layout_cache.get_mut().invalidate();
                self.needs_layout = true;
            }
            if inherited {
                // descendants inherit the new value: the next restyle re-runs
                // `update` for `n` itself, which re-lays the values over its
                // freshly cascaded base
                self.dom.mark_restyle_subtree(n);
            }
            // `n` itself repaints either way: the restyle compares with the
            // style stored just above and sees no change for it - a
            // `caret-color` keyframe would never reach the caret
            if !self.paint_dirty.contains(&n) {
                self.paint_dirty.push(n);
            }
            if !ea.empty() {
                self.animations.elements.insert(n, ea);
            }
        }
        self.animations.tick_nodes = nodes;
        any
    }

    /// `el.animate(keyframes, options)` (ADR-0102): run `keyframes` on `n`
    /// like a CSS animation with `params`, until it finishes or the script
    /// cancels it. Its id (0 when `n` isn't an element).
    #[cfg(feature = "script")]
    pub(crate) fn script_animate(
        &mut self,
        n: NodeId,
        keyframes: rwg_css::animation::Keyframes,
        params: ScriptAnimParams,
    ) -> u64 {
        if !self.dom.get(n).is_some_and(|x| x.is_element()) {
            return 0;
        }
        // not styled yet (a script running at load): the first restyle
        // brings the real base and rebuilds the tracks from it
        let base = match self.animations.elements.get(&n) {
            Some(e) => e.base.clone(),
            None => self
                .styles
                .get(&n)
                .cloned()
                .unwrap_or_else(|| Rc::new(ComputedStyle::initial())),
        };
        let parent_fs = self
            .dom
            .parent(n)
            .and_then(|p| self.styles.get(&p))
            .map_or(self.stylist.root_font_size, |s| s.font_size);
        let keyframes = Rc::new(keyframes);
        let tracks = build_tracks(&keyframes, &base, &self.stylist, parent_fs);
        self.animations.last_script_anim += 1;
        let id = self.animations.last_script_anim;
        let now = self.animations.now_or_clock();
        let a = CssAnim {
            script_id: id,
            name: Rc::from(""),
            keyframes,
            built_from: base.clone(),
            tracks,
            start: now,
            paused_at: None,
            duration: params.duration,
            delay: params.delay,
            iterations: params.iterations,
            direction: params.direction,
            fill: params.fill,
            timing: params.easing,
            started: true,
            iteration: 0.0,
            ended: false,
        };
        let e = self
            .animations
            .elements
            .entry(n)
            .or_insert_with(|| ElementAnims {
                base,
                running: Vec::new(),
                css: Vec::new(),
                #[cfg(feature = "script")]
                scripted: Vec::new(),
                bar: None,
                bar_width: None,
                at: now,
            });
        e.scripted.push(a);
        self.dirty_flag.set(true);
        id
    }

    /// `cancel` / `finish` / `pause` / `play` an `el.animate()` animation
    /// (ADR-0102). Whether it exists.
    #[cfg(feature = "script")]
    pub(crate) fn script_animation_control(&mut self, id: u64, op: &str) -> bool {
        let now = self.animations.now_or_clock();
        let Some((&n, e)) = self
            .animations
            .elements
            .iter_mut()
            .find(|(_, e)| e.scripted.iter().any(|a| a.script_id == id))
        else {
            return false;
        };
        let i = e.scripted.iter().position(|a| a.script_id == id).unwrap();
        let a = &mut e.scripted[i];
        let layout = a.props().any(|p| p.layout());
        let inherited = a.props().any(|p| p.inherited());
        match op {
            ident::CANCEL => {
                e.scripted.remove(i);
            }
            "pause" => {
                if a.paused_at.is_none() {
                    a.paused_at = Some(now);
                }
            }
            "play" => {
                if let Some(at) = a.paused_at.take() {
                    a.start += now - at;
                }
                if a.ended {
                    // a finished one plays again from the start
                    a.start = now;
                    a.ended = false;
                }
            }
            "finish" => {
                if a.iterations.is_finite() {
                    a.paused_at = None;
                    a.start = now - a.delay as f64 - a.active_duration();
                }
            }
            _ => return true,
        }
        let style = if e.empty() {
            let base = e.base.clone();
            self.animations.elements.remove(&n);
            base
        } else {
            e.at = now;
            Animations::animated(e, now)
        };
        self.styles.insert(n, style);
        if layout {
            self.layout_cache.get_mut().invalidate();
            self.needs_layout = true;
        }
        if inherited {
            self.dom.mark_restyle_subtree(n);
        } else if !self.paint_dirty.contains(&n) {
            self.paint_dirty.push(n);
        }
        self.dirty_flag.set(true);
        true
    }

    /// The `el.animate()` animations that finished since last asked.
    #[cfg(feature = "script")]
    pub(crate) fn take_script_finished(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.animations.script_finished)
    }

    /// Put scroll container `n` at `pos` (clamped to its range): the one
    /// writer of scroll offsets - immediate scrolls and smooth-scroll
    /// frames alike (ADR-0101). Marks the repaint and shows an overlay bar.
    /// The applied delta.
    pub(crate) fn write_scroll(&mut self, n: NodeId, pos: rwg_geom::Point) -> rwg_geom::Point {
        let cur = self.scroll_at(n);
        let p = self.clamp_scroll(n, pos);
        let delta = rwg_geom::Point::new(p.x - cur.x, p.y - cur.y);
        if delta == rwg_geom::Point::ZERO {
            return delta;
        }
        self.scroll.insert(n, p);
        self.overlay_bar_activity(n);
        // `scroll` this frame, `scrollend` once it rests (ADR-0110)
        if !self.animations.scrolled.contains(&n) {
            self.animations.scrolled.push(n);
        }
        let now = self.animations.now_or_clock();
        self.animations.scroll_ends.insert(n, now + SCROLLEND_QUIET);
        // page scroll -> the page transform patch; an element scroll frame ->
        // incremental, confined to its subtree
        self.mark_scroll_dirty(n);
        delta
    }

    pub(crate) fn mark_scroll_dirty(&mut self, n: NodeId) {
        if n == self.root {
            self.page_scroll_dirty = true;
        } else if !self.scroll_dirty.contains(&n) {
            self.scroll_dirty.push(n);
        }
    }

    /// A smooth scroll of `n` by `(dx, dy)` from where it's headed (so
    /// repeated requests add up); the delta it will have moved once there.
    pub(crate) fn smooth_scroll_by(
        &mut self,
        n: NodeId,
        dx: f32,
        dy: f32,
        ms: f64,
    ) -> rwg_geom::Point {
        let cur = self.scroll_at(n);
        let aim = self.animations.scrolls.get(&n).map_or(cur, |a| a.to);
        let to = self.clamp_scroll(n, rwg_geom::Point::new(aim.x + dx, aim.y + dy));
        if to == cur {
            self.animations.scrolls.remove(&n);
            return rwg_geom::Point::ZERO;
        }
        let start = self.animations.now_or_clock();
        self.animations.scrolls.insert(
            n,
            ScrollAnim {
                from: cur,
                to,
                start,
                ms,
            },
        );
        rwg_geom::Point::new(to.x - cur.x, to.y - cur.y)
    }

    /// `scroll-behavior: smooth` on scroll container `n`; for the page,
    /// `<html>`'s, else `<body>`'s.
    pub(crate) fn scrolls_smoothly(&self, n: NodeId) -> bool {
        let smooth = |x: NodeId| self.styles.get(&x).is_some_and(|s| s.rare().scroll_smooth);
        if n == self.root {
            let body = self.body();
            return self.dom.parent(body).is_some_and(smooth) || smooth(body);
        }
        smooth(n)
    }

    /// `n` scrolled (ADR-0100): show its overlay scrollbar - the page's
    /// when `n` is the document - for [`BAR_HOLD`] ms, then fade it over
    /// [`BAR_FADE`]. Nothing for a scroller with a reserved bar. The
    /// caller repaints (a scroll does anyway).
    pub(crate) fn overlay_bar_activity(&mut self, n: NodeId) -> bool {
        let now = self.animations.now_or_clock();
        // a held bar stays held
        self.set_overlay_bar(n, |t| Some(t.map_or(now, |t| t.max(now))))
    }

    /// `n`'s overlay bar shows because the pointer moved (ADR-0105):
    /// [`overlay_bar_activity`](Self::overlay_bar_activity), repainting it
    /// when it wasn't fully shown.
    pub(crate) fn overlay_bar_reveal(&mut self, n: NodeId) {
        if self.overlay_bar_activity(n) {
            self.repaint_overlay_bar(n);
        }
    }

    /// Field activity and window activation start a fresh visible interval.
    /// Manual caret-color animations restart at 0% too (ADR-0150).
    pub(crate) fn restart_caret(&mut self, n: NodeId) {
        self.caret_phase = true;
        self.caret_epoch += 1;
        let manual = self.styles.get(&n).is_some_and(|s| {
            s.inh().caret_animation == rwg_css::properties::CaretAnimation::Manual
        });
        if !manual {
            return;
        }
        let now = self.animations.now_or_clock();
        let Some(e) = self.animations.elements.get_mut(&n) else {
            return;
        };
        let mut any = false;
        for a in e.animations_mut() {
            if a.paused_at.is_none()
                && !a.ended
                && a.tracks.iter().any(|t| t.prop == AnimProp::CaretColor)
            {
                // from the delay's end, so a restart shows 0% at once
                a.start = now - a.delay.max(0.0) as f64;
                a.iteration = 0.0;
                any = true;
            }
        }
        if any {
            // laid over again on the next frame
            e.at = f64::NEG_INFINITY;
            self.dirty_flag.set(true);
        }
    }

    /// The pointer holds the overlay bar of `n` visible (ADR-0105).
    /// On release it stays visible for [`BAR_HOLD`] ms before fading.
    pub(crate) fn hold_overlay_bar(&mut self, n: Option<NodeId>) {
        let old = self.animations.bar_held;
        if old == n {
            return;
        }
        self.animations.bar_held = n;
        let now = self.animations.now_or_clock();
        if let Some(o) = old {
            self.set_overlay_bar(o, |t| t.map(|_| now));
            self.widen_overlay_bar(o, 0.0);
        }
        if let Some(n) = n {
            if self.set_overlay_bar(n, |_| Some(BAR_HELD)) {
                self.repaint_overlay_bar(n);
            }
            self.widen_overlay_bar(n, 1.0);
        }
    }

    /// Start `n`'s overlay bar thumb toward `to` (1 full, 0 thin) from its
    /// current width (ADR-0112); the frames carry it there. Nothing for a
    /// bar that isn't an overlay one.
    fn widen_overlay_bar(&mut self, n: NodeId, to: f32) {
        let now = self.animations.now_or_clock();
        if n == self.root {
            if self.page_bars_reserved() {
                return;
            }
            let w = self.animations.page_bar_width;
            self.animations.page_bar_width = Some(BarWidth::toward(w, to, now));
            self.dirty_flag.set(true);
            return;
        }
        // `set_overlay_bar` made the entry if it's an overlay bar
        let Some(e) = self.animations.elements.get_mut(&n) else {
            return;
        };
        e.bar_width = Some(BarWidth::toward(e.bar_width, to, now));
        let style = Animations::animated(e, now);
        self.styles.insert(n, style);
        self.repaint_overlay_bar(n);
    }

    /// Set `n`'s overlay bar clock (the page's for the document) to
    /// `f(its clock)`. Whether its visibility changed. A bar whose fade
    /// moved earlier (let go) wakes the host to re-read
    /// `next_timer_in`; a later one needs nothing - an early wake finds no
    /// fade and asks again.
    fn set_overlay_bar(&mut self, n: NodeId, f: impl FnOnce(Option<f64>) -> Option<f64>) -> bool {
        let now = self.animations.now_or_clock();
        let alpha = |t: Option<f64>| t.map_or(0.0, |t| bar_alpha(t, now));
        if n == self.root {
            if self.page_bars_reserved() {
                return false;
            }
            let old = self.animations.page_bar;
            let new = f(old);
            self.animations.page_bar = new;
            if new < old {
                self.dirty_flag.set(true);
            }
            return alpha(new) != alpha(old);
        }
        let Some(cs) = self.styles.get(&n).cloned() else {
            return false;
        };
        let overlay = cs.rare().scrollbar_gutter == rwg_css::properties::ScrollbarGutter::Overlay
            || cs.overflow_x == rwg_css::properties::Overflow::ScrollIndicator
            || cs.overflow_y == rwg_css::properties::Overflow::ScrollIndicator;
        if !overlay {
            return false;
        }
        let old = self.animations.elements.get(&n).and_then(|e| e.bar);
        let new = f(old);
        if new == old {
            return false;
        }
        if new < old {
            self.dirty_flag.set(true);
        }
        let e = self
            .animations
            .elements
            .entry(n)
            .or_insert_with(|| ElementAnims {
                base: cs,
                running: Vec::new(),
                css: Vec::new(),
                #[cfg(feature = "script")]
                scripted: Vec::new(),
                bar: None,
                bar_width: None,
                at: now,
            });
        e.bar = new;
        if alpha(new) == alpha(old) {
            return false;
        }
        e.at = now;
        let style = Animations::animated(e, now);
        self.styles.insert(n, style);
        true
    }

    /// The page's overlay bar visibility now, 0..=1: its fade (ADR-0100),
    /// or 1 with `scrollbar-reveal: always` on the body (ADR-0105).
    pub(crate) fn page_bar_alpha(&self) -> f32 {
        let always = self.styles.get(&self.body()).is_some_and(|s| {
            s.inh().scrollbar_reveal == rwg_css::properties::ScrollbarReveal::Always
        });
        if always {
            1.0
        } else {
            self.animations.page_bar_alpha()
        }
    }

    /// An overlay bar's visibility changed outside a scroll or a frame.
    fn repaint_overlay_bar(&mut self, n: NodeId) {
        if n == self.root {
            self.page_scroll_dirty = true;
        } else if !self.paint_dirty.contains(&n) {
            self.paint_dirty.push(n);
        }
        self.dirty_flag.set(true);
    }

    /// `n` is about to stop painting with `old`: repaint where its
    /// shadow / outline reached and where its transform put it, and drop
    /// the cached hit bounds a transform moves.
    fn forget_old_ink(&mut self, n: NodeId, old: &ComputedStyle) {
        let Some(b) = self.layout.get(n).map(|l| l.border_box) else {
            // an inline element: its boxes on its lines (ADR-0235)
            let overflow = rwg_paint::ink_overflow(old);
            for r in self.inline_box_rects(n) {
                self.stale_ink.push((n, r.inflate(overflow)));
            }
            return;
        };
        if old.raw_get(ident::TRANSFORM).is_some() {
            *self.hit_bounds.get_mut() = None;
        }
        self.stale_ink.push((n, rwg_paint::ink_bounds(old, b)));
    }

    /// After a layout: the `width` / `height` transitions heading to
    /// `auto` that this layout measured (their elements laid out at
    /// `auto`) get that size as their end, and their elements the
    /// frame's value (ADR-0109). Whether any did: the caller lays out
    /// again before painting.
    pub(crate) fn measure_auto_ends(&mut self) -> bool {
        if self.animations.elements.is_empty() {
            return false;
        }
        let now = self.animations.now;
        let mut any = false;
        for (&n, e) in self.animations.elements.iter_mut() {
            if !e.running.iter().any(|r| r.measure_to) {
                continue;
            }
            let Some(b) = self.layout.get(n) else {
                continue; // no box: it stays at `auto`
            };
            // the size `width` / `height` mean under its `box-sizing`
            let (w, h) = if e.base.box_sizing == rwg_css::properties::BoxSizing::BorderBox {
                (b.border_box.w, b.border_box.h)
            } else {
                (b.content_box.w, b.content_box.h)
            };
            for r in e.running.iter_mut().filter(|r| r.measure_to) {
                let px = if r.prop == AnimProp::Width { w } else { h };
                r.to = AnimValue::Length(rwg_css::values::LengthValue::Dip(px));
                r.measure_to = false;
            }
            self.styles.insert(n, Animations::animated(e, now));
            any = true;
        }
        any
    }

    /// The scroll containers to send `scroll` to - those that moved since
    /// the last call - and `scrollend` to: those at rest, with no smooth
    /// scroll in flight and no thumb drag (ADR-0110). Removed elements are
    /// left out.
    pub(crate) fn take_scroll_events(&mut self) -> (ScrollNodes, ScrollNodes) {
        let a = &mut self.animations;
        if a.scrolled.is_empty() && a.scroll_ends.is_empty() {
            return Default::default();
        }
        let now = a.read_clock();
        // drained, not taken: the list keeps its allocation for next frame
        let mut scrolled: ScrollNodes = a.scrolled.drain(..).collect();
        let mut ended: ScrollNodes = a
            .scroll_ends
            .iter()
            .filter(|&(n, &due)| {
                due <= now && !a.scrolls.contains_key(n) && a.scroll_drag != Some(*n)
            })
            .map(|(&n, _)| n)
            .collect();
        for n in &ended {
            a.scroll_ends.remove(n);
        }
        let live = |n: &NodeId| self.dom.get(*n).is_some();
        a.scroll_ends.retain(|n, _| live(n));
        scrolled.retain(|n| live(n));
        ended.retain(|n| live(n));
        (scrolled, ended)
    }

    /// The queued transition / animation events, for the document to
    /// dispatch.
    pub(crate) fn take_transition_events(&mut self) -> Vec<AnimEvent> {
        std::mem::take(&mut self.animations.events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_mix_premultiplied() {
        let red = Color::rgb(255, 0, 0);
        // to transparent: stays red while it fades, no grey
        let half = mix(red, Color::TRANSPARENT, 0.5);
        assert_eq!((half.r, half.g, half.b), (255, 0, 0));
        assert_eq!(half.a, 128);
        let blue = Color::rgb(0, 0, 255);
        assert_eq!(mix(red, blue, 0.5), Color::rgb(128, 0, 128));
        assert_eq!(mix(red, blue, 0.0), red);
        assert_eq!(mix(red, blue, 1.0), blue);
        // overshoot clamps
        let o = mix(red, blue, 1.3);
        assert_eq!((o.r, o.b), (0, 255));
    }
}
