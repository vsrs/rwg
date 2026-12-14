//! Separate an animation tick from an ordinary pump. Headless callers
//! still get one tick per pump until a host takes over the clock.

use crate::Document;

/// Animation scheduling for a native window with the `vsync` feature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FramePacing {
    /// Follow the platform's display clock while the window needs frames.
    #[default]
    Vsync,
    /// Run as fast as the event loop and renderer allow. For profiling.
    Uncapped,
    /// Use the legacy timer. Also reported when a display clock fails.
    Timer,
}

type Animation = Box<dyn FnMut(&mut Document, f64) -> bool>;

#[derive(Default)]
pub(crate) struct Frames {
    driven: bool,
    ready: bool,
    pub(crate) animation: Option<Animation>,
    rendered: Option<Box<dyn FnMut(FramePacing)>>,
}

impl Document {
    /// Install a native animation before style and layout. The time is in
    /// milliseconds on the document clock, like JS requestAnimationFrame.
    /// Return true to request another frame. Replaces the previous animation.
    pub fn animate(&mut self, update: impl FnMut(&mut Document, f64) -> bool + 'static) {
        self.frames.animation = Some(Box::new(update));
    }

    /// Observe successful main-window draws on the UI thread, including
    /// expose and resize. This does not request frames or wait for scanout.
    pub fn on_frame_rendered(&mut self, observe: impl FnMut(FramePacing) + 'static) {
        self.frames.rendered = Some(Box::new(observe));
    }

    /// Host interface: reserve animation ticks for explicit frame notifications.
    #[doc(hidden)]
    pub fn use_frame_clock(&mut self) {
        self.frames.driven = true;
    }

    /// Host interface: authorize exactly one tick, consumed by the next pump.
    #[doc(hidden)]
    pub fn begin_animation_frame(&mut self) {
        self.frames.ready = true;
    }

    /// Host interface: called only after a successful draw.
    #[doc(hidden)]
    pub fn frame_rendered(&mut self, pacing: FramePacing) {
        if let Some(report) = &mut self.frames.rendered {
            report(pacing);
        }
    }

    pub(crate) fn take_animation_frame(&mut self) -> bool {
        std::mem::take(&mut self.frames.ready) || !self.frames.driven
    }

    pub(crate) fn run_native_frame(&mut self) {
        if let Some(mut f) = self.frames.animation.take() {
            let (now, generation) = {
                let d = self.inner.borrow();
                (d.animations.now_or_clock(), d.lifecycle.generation)
            };
            if f(self, now)
                && self.frames.animation.is_none()
                && self.inner.borrow().lifecycle.generation == generation
            {
                self.frames.animation = Some(f);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{CrudeText, Document};
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn one_update_per_tick_then_idle_and_restart() {
        let mut d = Document::new();
        d.use_frame_clock();
        d.load_html("<div>clock</div>");
        let count = Rc::new(Cell::new(0));
        let updates = count.clone();
        d.animate(move |_, now| {
            assert_eq!(now, 42.);
            updates.set(updates.get() + 1);
            false
        });
        d.pump(&mut CrudeText);
        assert!(d.animating());
        assert_eq!(count.get(), 0);
        d.set_animation_time(42.);
        d.begin_animation_frame();
        d.begin_animation_frame();
        d.pump(&mut CrudeText);
        assert!(!d.animating());
        d.animate(|_, _| false);
        d.pump(&mut CrudeText);
        assert!(d.animating());
        d.begin_animation_frame();
        d.pump(&mut CrudeText);
        assert!(!d.animating());
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn reload_drops_the_old_animation_even_from_inside_a_callback() {
        let mut d = Document::new();
        d.load_html("<div>old</div>");
        d.animate(|d, _| {
            d.load_html("<div>new</div>");
            true
        });
        d.pump(&mut CrudeText);
        assert!(!d.animating());
    }

    #[cfg(feature = "script")]
    #[test]
    fn timer_and_repaint_do_not_consume_raf() {
        let mut d = Document::new();
        d.use_frame_clock();
        d.set_animation_time(0.);
        d.load_html("<script>var log = ''; setTimeout(()=>log+='t',5); function step(){log+='f'; if(log.length<3)requestAnimationFrame(step)} requestAnimationFrame(step)</script>");
        d.pump(&mut CrudeText);
        d.set_animation_time(6.);
        d.pump(&mut CrudeText);
        assert_eq!(d.eval_script("log").unwrap(), r#""t""#);
        for (now, expected) in [(16., "tf"), (100., "tff")] {
            d.set_animation_time(now);
            d.begin_animation_frame();
            d.pump(&mut CrudeText);
            d.pump(&mut CrudeText);
            assert_eq!(d.eval_script("log").unwrap(), format!("{expected:?}"));
        }
        assert!(!d.animating());
    }
}
