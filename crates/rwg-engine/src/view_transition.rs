//! View-Transitions-style effects (ADR-0098): animate an element - or the
//! page - from how it looked to how it looks after a change, whatever the
//! change was (new content, a different layout, a class flip).
//!
//! The "before" snapshot is a list of draw commands, not a bitmap: the
//! element's subtree is painted into a scratch recorder at the start. Each
//! frame, once paint has (re)emitted the element's span with its new
//! state, `DocInner::wrap_view_transitions` replaces that span with both
//! states composed through the commands every backend already runs -
//! opacity layers, transforms, a clip. Nothing in paint or the window
//! knows about effects.
//!
//! The effects are the behavioural reference's set, as parameters (ADR-0093): `blend`,
//! `blend-atop`, `slide-*`, `slide-over-*`, `remove-*` (`scroll-*` is
//! `slide-*`), for `left` / `right` / `top` / `bottom`.

use rwg_value::names::ident;
use std::rc::Rc;

use rwg_css::transition::Easing;
use rwg_dom::NodeId;
use rwg_geom::{Affine, Rect};
use rwg_gfx::{Corners, DisplayList, DrawCmd, NodeSpan};

use crate::DocInner;

/// Where a sliding effect moves the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Top,
    Bottom,
}

/// How the old and new states are composed (ADR-0098).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// the old fades out while the new fades in
    Blend,
    /// the new fades in over the old, which stays opaque underneath
    BlendAtop,
    /// the new pushes the old out, both moving
    Slide(Direction),
    /// the new slides in over the old, which stays
    SlideOver(Direction),
    /// the old slides out, uncovering the new, which stays
    Remove(Direction),
}

impl Effect {
    /// `blend`, `blend-atop`, `slide-left`, `slide-over-top`,
    /// `remove-right`, `scroll-bottom` (= `slide-bottom`), ...
    pub fn parse(name: &str) -> Option<Effect> {
        let name = name.trim().to_ascii_lowercase();
        let dir = |s: &str| {
            Some(match s {
                "left" => Direction::Left,
                "right" => Direction::Right,
                "top" => Direction::Top,
                "bottom" => Direction::Bottom,
                _ => return None,
            })
        };
        Some(match name.as_str() {
            "blend" => Effect::Blend,
            "blend-atop" => Effect::BlendAtop,
            _ => {
                let (kind, d) = name.rsplit_once('-')?;
                let d = dir(d)?;
                match kind {
                    "slide-over" => Effect::SlideOver(d),
                    "slide" | ident::SCROLL => Effect::Slide(d),
                    "remove" => Effect::Remove(d),
                    _ => return None,
                }
            }
        })
    }
}

/// What a view transition does and how long it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewTransitionOptions {
    pub effect: Effect,
    /// ms
    pub duration: f32,
    pub easing: Easing,
}

impl Default for ViewTransitionOptions {
    /// A 250 ms `ease` blend.
    fn default() -> Self {
        ViewTransitionOptions {
            effect: Effect::Blend,
            duration: 250.0,
            easing: Easing::EASE,
        }
    }
}

/// A running view transition.
pub(crate) struct ViewTransition {
    pub(crate) node: NodeId,
    pub(crate) opts: ViewTransitionOptions,
    /// ms on the animation clock
    pub(crate) start: f64,
    /// the element painted as it was
    pub(crate) old: Rc<[DrawCmd]>,
    /// its border box then - repainted every frame, in case it moved
    pub(crate) old_box: Rect,
}

impl ViewTransition {
    /// Eased progress at `now`, `None` once done.
    fn eased(&self, now: f64) -> Option<f32> {
        let t = (now - self.start) / self.opts.duration.max(1.0) as f64;
        (t < 1.0).then(|| self.opts.easing.eval(t.max(0.0) as f32))
    }

    /// The span's commands composed with the old ones at eased progress
    /// `e`; also where the new commands start in the result.
    fn compose(&self, new: &[DrawCmd], bx: Rect, e: f32) -> (Vec<DrawCmd>, usize) {
        let old = &self.old[..];
        let mut out = Vec::with_capacity(old.len() + new.len() + 8);
        let clip = bx.union(self.old_box);
        let shift = |d: Direction, amount: f32| match d {
            Direction::Left => Affine::translate(-amount * bx.w, 0.0),
            Direction::Right => Affine::translate(amount * bx.w, 0.0),
            Direction::Top => Affine::translate(0.0, -amount * bx.h),
            Direction::Bottom => Affine::translate(0.0, amount * bx.h),
        };
        let push_clip = |out: &mut Vec<DrawCmd>| {
            out.push(DrawCmd::PushClip {
                rect: clip,
                corners: Corners::ZERO,
            })
        };
        let wrapped = |out: &mut Vec<DrawCmd>, open: DrawCmd, close: DrawCmd, cmds: &[DrawCmd]| {
            out.push(open);
            let at = out.len();
            out.extend_from_slice(cmds);
            out.push(close);
            at
        };
        let new_at = match self.opts.effect {
            Effect::Blend => {
                wrapped(
                    &mut out,
                    DrawCmd::PushOpacity(1.0 - e),
                    DrawCmd::PopOpacity,
                    old,
                );
                wrapped(&mut out, DrawCmd::PushOpacity(e), DrawCmd::PopOpacity, new)
            }
            Effect::BlendAtop => {
                out.extend_from_slice(old);
                wrapped(&mut out, DrawCmd::PushOpacity(e), DrawCmd::PopOpacity, new)
            }
            Effect::Slide(d) => {
                // both move the same way: the old leaves towards `d`, the
                // new follows it in from the opposite side
                push_clip(&mut out);
                let t_old = DrawCmd::PushTransform(shift(d, e));
                wrapped(&mut out, t_old, DrawCmd::PopTransform, old);
                let t_new = DrawCmd::PushTransform(shift(d, e - 1.0));
                let at = wrapped(&mut out, t_new, DrawCmd::PopTransform, new);
                out.push(DrawCmd::PopClip);
                at
            }
            Effect::SlideOver(d) => {
                push_clip(&mut out);
                out.extend_from_slice(old);
                let t_new = DrawCmd::PushTransform(shift(d, e - 1.0));
                let at = wrapped(&mut out, t_new, DrawCmd::PopTransform, new);
                out.push(DrawCmd::PopClip);
                at
            }
            Effect::Remove(d) => {
                push_clip(&mut out);
                let at = out.len();
                out.extend_from_slice(new);
                let t_old = DrawCmd::PushTransform(shift(d, e));
                wrapped(&mut out, t_old, DrawCmd::PopTransform, old);
                out.push(DrawCmd::PopClip);
                at
            }
        };
        (out, new_at)
    }
}

impl DocInner {
    /// Start a view transition on `node` (ADR-0098): its subtree as it
    /// paints now is the old state; whatever changes before the next frames
    /// is the new one. A transition already running on `node` is replaced,
    /// starting from what's on screen. `false` when `node` has no box.
    pub(crate) fn start_view_transition(
        &mut self,
        node: NodeId,
        opts: ViewTransitionOptions,
    ) -> bool {
        let Some(old_box) = self.layout.get(node).map(|l| l.border_box) else {
            return false;
        };
        let Some(old) = self.capture_subtree(node) else {
            return false;
        };
        let start = self.animations.now_or_clock();
        self.animations.views.retain(|v| v.node != node);
        self.animations.views.push(ViewTransition {
            node,
            opts,
            start,
            old: old.into(),
            old_box,
        });
        if !self.paint_dirty.contains(&node) {
            self.paint_dirty.push(node);
        }
        self.dirty_flag.set(true);
        true
    }

    /// `root`'s subtree painted into a scratch recorder, as the
    /// incremental repaint would emit it.
    fn capture_subtree(&mut self, root: NodeId) -> Option<Vec<DrawCmd>> {
        if !self.dom.get(root).is_some_and(|n| n.is_element()) {
            return None;
        }
        let DocInner {
            dom,
            styles,
            scroll,
            layout,
            viewport,
            behaviors,
            #[cfg(feature = "tree")]
            trees,
            caret_phase,
            system_caret_blink,
            doc_id,
            unscrolled,
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            image_animations,
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            animations,
            ..
        } = self;
        let (dom, styles, scroll, behaviors) = (&*dom, &*styles, &*scroll, &*behaviors);
        let (caret_on, system) = (*caret_phase, *system_caret_blink);
        let doc_id = *doc_id;
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        let image_of = |url: &str| image_animations.resolve(doc_id, url, animations.now);
        #[cfg(not(any(feature = "animated-gif", feature = "animated-webp")))]
        let image_of = |url: &str| crate::host::resolve_image(doc_id, url);
        let overlay = |canvas: &mut dyn rwg_gfx::Canvas, id: NodeId, content_box: Rect| {
            #[cfg(feature = "tree")]
            crate::tree::paint_overlay(canvas, dom, trees, id);
            let Some(bl) = behaviors.get(&id) else { return };
            let Some(style) = styles.get(&id).map(|r| &**r) else {
                return;
            };
            for a in bl {
                a.ctl.paint(&mut crate::behavior::BehaviorPaintCtx {
                    canvas: &mut *canvas,
                    dom,
                    node: id,
                    content_box,
                    style,
                    caret_on: caret_on || crate::behavior::caret_blink_ms(style, system).is_none(),
                });
            }
        };
        let hooks = rwg_paint::PaintHooks::new(Some(&overlay));
        #[cfg(feature = "tree")]
        let underlay = |canvas: &mut dyn rwg_gfx::Canvas, id: NodeId, _| {
            crate::tree::paint_underlay(canvas, dom, trees, id, Some(&image_of))
        };
        #[cfg(feature = "tree")]
        let hooks = hooks.with_underlay(Some(&underlay));
        let fallback = rwg_css::ComputedStyle::initial();
        let mut rec = rwg_gfx::RecordingCanvas::new(*viewport);
        rwg_paint::paint_subtree_skipping_with_hooks(
            &mut rec,
            dom,
            layout,
            root,
            |id| styles.get(&id).map(|r| &**r).unwrap_or(&fallback),
            |id| scroll.get(&id).copied().unwrap_or(rwg_geom::Point::ZERO),
            hooks,
            Some(&image_of),
            unscrolled,
        );
        Some(rec.list().cmds().to_vec())
    }

    /// After a paint: replace each running view transition's span with
    /// the old and new states composed at this frame's progress - for the
    /// transitions this paint re-emitted (`all`, or those whose element is
    /// in or under one of `roots`), so a span is never wrapped twice.
    pub(crate) fn wrap_view_transitions(
        &self,
        list: &mut DisplayList,
        all: bool,
        roots: &[NodeId],
    ) {
        let now = self.animations.now;
        for v in &self.animations.views {
            let covered = all
                || roots.contains(&v.node)
                || self.dom.ancestors(v.node).any(|a| roots.contains(&a));
            if !covered {
                continue;
            }
            let Some(e) = v.eased(now) else { continue };
            let key = rwg_dom::node_key(v.node);
            let Some(span) = list.spans().iter().find(|s| s.owner == key).copied() else {
                continue;
            };
            let bx = self.layout.get(v.node).map_or(v.old_box, |l| l.border_box);
            let (s, t) = (span.start as usize, span.end as usize);
            let (composed, new_at) = v.compose(&list.cmds()[s..t], bx, e);
            // the spans inside move with the new commands; the element's own
            // covers the whole composition
            let mut spans: Vec<NodeSpan> = list
                .spans()
                .iter()
                .filter(|x| x.owner != key && x.start as usize >= s && x.end as usize <= t)
                .map(|x| NodeSpan {
                    owner: x.owner,
                    start: x.start - span.start + new_at as u32,
                    end: x.end - span.start + new_at as u32,
                })
                .collect();
            spans.push(NodeSpan {
                owner: key,
                start: 0,
                end: composed.len() as u32,
            });
            list.splice_subtree(s..t, &composed, &spans);
        }
    }

    /// A frame for the view transitions: each running one repaints its
    /// element (and where it was); a finished one repaints it once more,
    /// plain. Whether any ran.
    pub(crate) fn tick_view_transitions(&mut self, now: f64) -> bool {
        if self.animations.views.is_empty() {
            return false;
        }
        let views = std::mem::take(&mut self.animations.views);
        let mut kept = Vec::with_capacity(views.len());
        for v in views {
            if self.dom.get(v.node).is_none() {
                continue;
            }
            if !self.paint_dirty.contains(&v.node) {
                self.paint_dirty.push(v.node);
            }
            self.stale_ink.push((v.node, v.old_box));
            if v.eased(now).is_some() {
                kept.push(v);
            }
        }
        self.animations.views = kept;
        true
    }
}
