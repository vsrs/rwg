//! The frame pump (`Document::pump`): restyle -> reconcile -> layout ->
//! paint, once per frame; see `docs/frame.md`.

use super::*;

impl DocInner {
    fn labels_expired(&self) -> bool {
        self.animations
            .label_deadline
            .is_some_and(|due| due <= self.animations.now_or_clock())
    }

    /// Both the settle loop and the host must see subtree repaints posted
    /// after paint, even if the pump has already cleared the wake flag.
    fn has_frame_requests(&self) -> bool {
        self.needs_restyle
            || self.needs_layout
            || self.needs_paint
            || self.page_scroll_dirty
            || !self.scroll_dirty.is_empty()
            || !self.paint_dirty.is_empty()
    }
}

impl Document {
    // --- frame pump ---------------------------------------------

    /// Reconcile styles/layout/paint. Returns `true` if the display list changed.
    pub fn pump(&mut self, measure: &mut dyn TextMeasure) -> bool {
        self.pump_timed(measure).changed
    }

    /// Like [`pump`](Self::pump) but also returns per-phase wall-clock timing -
    /// for host profiling and the `bench` example.
    ///
    /// Runs up to `MAX_PUMP_PASSES` (4) passes so a component that builds its own
    /// DOM in `attached()` (or any deferred action that dirties the tree)
    /// settles **this** call instead of a frame later. If it never settles the
    /// last pass logs and bails - an `attached()` in an infinite mutate loop
    /// can't wedge the pump.
    pub fn pump_timed(&mut self, measure: &mut dyn TextMeasure) -> PumpStats {
        // Release only the prepared geometry. The painted layout still
        // owns its shared lines and an idle wake needs no new frame.
        {
            let mut d = self.inner.borrow_mut();
            if d.labels_expired() {
                d.layout_cache.get_mut().release_prepared();
                d.animations.label_deadline = None;
            }
        }
        #[cfg(feature = "a11y")]
        {
            let mut d = self.inner.borrow_mut();
            if d.a11y_wanted {
                d.a11y_revision = crate::a11y::next_revision();
            }
        }
        self.run_remote_tasks();
        #[cfg(any(feature = "table", feature = "vtree"))]
        self.settle_thumb(false);
        #[cfg(all(feature = "vtree", feature = "script"))]
        self.run_script_trees();
        #[cfg(feature = "vtree")]
        self.poll_native_trees(true);
        #[cfg(all(feature = "table", feature = "script"))]
        self.run_script_tables();
        // Freeze asynchronous table replies for this frame. Viewport work may
        // continue between settle passes, but a fast producer must not keep
        // replacing the geometry while those passes are converging.
        #[cfg(feature = "table")]
        self.poll_native_tables(true);
        // a new animation frame: advance the transitions before anything
        // restyles, so a style change starts its transitions at this
        // frame's time (ADR-0094)
        // scripts' timers and animation-frame callbacks first: what they
        // change belongs to this frame (ADR-0099)
        #[cfg(feature = "vsync")]
        let frame = self.take_animation_frame();
        #[cfg(feature = "script")]
        self.run_script_timers(
            #[cfg(feature = "vsync")]
            frame,
        );
        #[cfg(feature = "vsync")]
        if frame {
            self.run_native_frame();
        }
        let t = std::time::Instant::now();
        let smooth_scrolling = !self.inner.borrow().animations.scrolls.is_empty();
        #[cfg(not(feature = "vsync"))]
        let animated = self.inner.borrow_mut().tick_animations();
        #[cfg(feature = "vsync")]
        let animated = {
            let mut d = self.inner.borrow_mut();
            if frame || !d.animations.active() {
                d.tick_animations()
            } else {
                // Input, deadlines and expose paints can pump between two
                // display ticks. Keep the pending behavior request and the
                // previous animated styles until the display asks for them.
                d.animations.now = d.animations.now_or_clock();
                false
            }
        };
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        let image_changed = {
            let mut d = self.inner.borrow_mut();
            let changed = d.image_animations.tick(d.animations.now);
            // A view transition contains frozen "before" commands as well as
            // live content. Keep its existing composition/repaint path.
            if changed && !d.animations.views.is_empty() {
                d.needs_paint = true;
                false
            } else {
                changed
            }
        };
        if smooth_scrolling {
            // content slid under a pointer that didn't move (ADR-0111)
            self.refresh_hover();
        }
        let mut total = PumpStats::default();
        if animated {
            // building the frame's animated styles is style work
            total.restyle = t.elapsed();
        }
        let mut passes = 0u32;
        loop {
            self.inner.borrow_mut().normalize_popup_items();
            let s = self.pump_once(measure);
            // A new modal or restyle can make the owner inert/hidden this
            // pass. Clear the popup before the host presents (ADR-0288).
            self.inner.borrow_mut().close_invalid_popup();
            passes += 1;
            // the pass may have dropped the focused element: nothing has
            // focus now, and its ancestors restyle in the next pass
            // (ADR-0274)
            self.fix_up_focus();
            // a textarea's script highlighter runs between passes, outside
            // the frame hooks (ADR-0141 section 5); its answer makes another pass
            #[cfg(all(feature = "script", feature = "textarea"))]
            self.run_script_highlights();
            total.restyle += s.restyle;
            total.layout += s.layout;
            total.paint += s.paint;
            total.views |= s.views;
            // a frame of several passes damages what each that painted did
            if s.changed {
                total.damage = match (total.changed, total.damage, s.damage) {
                    (false, _, d) => d,
                    (true, Some(a), Some(b)) => Some(a.union(b)),
                    _ => None,
                };
                total.changed = true;
            }
            // Like frame hooks (ADR-0151), readiness listeners may dirty
            // the DOM. Their work belongs to the next pass of this pump,
            // before a native host presents and goes idle (ADR-0284).
            self.dispatch_image_events();
            self.dispatch_lifecycle_events();
            if !self.has_pending_work() {
                break;
            }
            if passes >= MAX_PUMP_PASSES {
                self.diagnostics.emit(Diagnostic::new(
                    DiagnosticLevel::Warn,
                    "engine.pump",
                    format!(
                        "pump did not settle in {MAX_PUMP_PASSES} passes - a component \
                         `attached()` / deferred action keeps dirtying the tree"
                    ),
                ));
                break;
            }
        }
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        {
            let d = self.inner.borrow();
            if total.changed {
                d.image_animations.sync(
                    d.animations.now,
                    std::iter::once(&self.display_list)
                        .chain(self.view_lists.iter().map(|(_, list)| list)),
                );
            }
            if image_changed {
                let images = d.image_animations.patch(
                    d.animations.now,
                    std::iter::once(&mut self.display_list)
                        .chain(self.view_lists.iter_mut().map(|(_, list)| list)),
                );
                total.paint += images.paint;
                total.views |= images.views;
                if images.changed {
                    total.damage = match (total.changed, total.damage, images.damage) {
                        (false, _, damage) => damage,
                        (true, Some(a), Some(b)) => Some(a.union(b)),
                        _ => None,
                    };
                    total.changed = true;
                }
            }
        }
        self.dirty_flag.set(false);
        // the frame's reconcile may have attached / detached behaviors: hand
        // JS their methods now, not on the next drain (ADR-0132)
        self.reap_script_side();
        self.dispatch_transition_events();
        #[cfg(all(feature = "table", feature = "script"))]
        self.run_script_tables();
        #[cfg(all(feature = "vtree", feature = "script"))]
        self.run_script_trees();
        total
    }

    /// Fire the transition events the frame queued (ADR-0094), with no
    /// `inner` borrow held. A listener's own changes wait for the next pump.
    pub(crate) fn dispatch_transition_events(&mut self) {
        self.dispatch_scroll_events();
        // `el.animate()` animations that finished (ADR-0102)
        #[cfg(feature = "script")]
        {
            let done = self.inner.borrow_mut().take_script_finished();
            if !done.is_empty()
                && let Some(s) = &self.script
            {
                s.fire_animations_finished(&done);
                s.run_jobs();
            }
        }
        let events = self.inner.borrow_mut().take_transition_events();
        for e in events {
            if self.inner.borrow().dom.get(e.node).is_none() {
                continue;
            }
            let data = match e.subject {
                animation::EventSubject::Property(p) => {
                    crate::events::EventData::Transition(crate::events::TransitionData {
                        property_name: p,
                        elapsed_time: e.elapsed,
                    })
                }
                animation::EventSubject::Animation(name) => {
                    crate::events::EventData::Animation(crate::events::AnimationData {
                        animation_name: name.to_string(),
                        elapsed_time: e.elapsed,
                    })
                }
            };
            self.dispatch_event(
                crate::events::Event::new(e.kind, e.node)
                    .with_data(data)
                    .not_cancelable(),
            );
        }
    }

    /// `scroll` / `scrollend` for the frame (ADR-0110), only when something
    /// listens for them. The page's go to `<html>` and bubble, so a
    /// listener on `<html>` (where a script's `document.addEventListener`
    /// lands), the document node or the window gets them; an element's
    /// don't bubble.
    pub(crate) fn dispatch_scroll_events(&mut self) {
        // nobody to tell: no pending `scrollend`, and no wake for one
        let pending = !self.inner.borrow().animations.scroll_ends.is_empty();
        if pending && !self.listens_to(EventKind::ScrollEnd) {
            self.inner.borrow_mut().animations.scroll_ends.clear();
        }
        let (scrolled, ended) = self.inner.borrow_mut().take_scroll_events();
        for (kind, nodes) in [(EventKind::Scroll, scrolled), (EventKind::ScrollEnd, ended)] {
            if nodes.is_empty() || !self.listens_to(kind) {
                continue;
            }
            for n in nodes {
                let (root, html) = {
                    let d = self.inner.borrow();
                    (d.root, d.html_element())
                };
                let e = if n == root {
                    crate::events::Event::new(kind, html.unwrap_or(root))
                } else {
                    crate::events::Event::new(kind, n).no_bubble()
                };
                self.dispatch_event(e.not_cancelable());
            }
        }
    }

    /// Whether any listener - native, or a script's - takes `ty`.
    pub(crate) fn listens_to(&self, ty: EventKind) -> bool {
        self.inner.borrow().listeners.listens_to(&ty.into()) || {
            #[cfg(feature = "script")]
            {
                self.script
                    .as_ref()
                    .is_some_and(|s| s.listens_to(ty.as_str()))
            }
            #[cfg(not(feature = "script"))]
            {
                false
            }
        }
    }

    /// Start a view transition (ADR-0098) on `node` - the page (`<body>`)
    /// when `None`: its subtree as it paints now is the old state; change
    /// the document, and the next frames take it to the new one with
    /// `opts.effect`. `false` when the element has no box (nothing to
    /// animate; the change still happens).
    pub fn start_view_transition(
        &mut self,
        node: Option<NodeId>,
        opts: view_transition::ViewTransitionOptions,
    ) -> bool {
        let mut d = self.inner.borrow_mut();
        let node = node.unwrap_or_else(|| d.body());
        d.start_view_transition(node, opts)
    }

    /// [`start_view_transition`](Self::start_view_transition), then
    /// `change` - the `document.startViewTransition(callback)` shape.
    pub fn view_transition(
        &mut self,
        node: Option<NodeId>,
        opts: view_transition::ViewTransitionOptions,
        change: impl FnOnce(&mut Document),
    ) -> bool {
        let started = self.start_view_transition(node, opts);
        change(self);
        started
    }

    /// Fire the script timers that are due, then the queued
    /// `requestAnimationFrame` callbacks with the frame's time (ADR-0099).
    #[cfg(feature = "script")]
    pub(crate) fn run_script_timers(&mut self, #[cfg(feature = "vsync")] allow_frame: bool) {
        let (due, frame, now) = {
            let mut d = self.inner.borrow_mut();
            let now = d.animations.now_or_clock();
            let due = d.animations.timers.take_due(now);
            #[cfg(not(feature = "vsync"))]
            let allow_frame = true;
            let frame = allow_frame && std::mem::take(&mut d.animations.timers.frame_requested);
            (due, frame, now)
        };
        if due.is_empty() && !frame {
            return;
        }
        if let Some(s) = &self.script {
            if !due.is_empty() {
                s.fire_timers(&due);
            }
            if frame {
                s.fire_animation_frames(now);
            }
            s.run_jobs();
        }
        self.drain_deferred(false);
    }

    /// How long until a timer, cache expiry, sleeping CSS animation or image frame is due
    /// (ms; 0 when already due). The host should wake by then. Image playback
    /// uses `animated-gif` / `animated-webp` (ADR-0278, ADR-0280). `None` when nothing has a deadline.
    pub fn next_timer_in(&self) -> Option<f64> {
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        {
            let d = self.inner.borrow();
            let image = if d.image_animations.scheduled() {
                d.image_animations.next_in(d.animations.now_or_clock())
            } else {
                None
            };
            d.animations
                .next_timer_in()
                .into_iter()
                .chain(image)
                .min_by(f64::total_cmp)
        }
        #[cfg(not(any(feature = "animated-gif", feature = "animated-webp")))]
        self.inner.borrow().animations.next_timer_in()
    }

    /// Whether animation needs another frame now (ADR-0094). Sleeping
    /// animation steps and image frames use [`Self::next_timer_in`] instead.
    pub fn animating(&self) -> bool {
        #[cfg(feature = "vsync")]
        if self.frames.animation.is_some() {
            return true;
        }
        let d = self.inner.borrow();
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        if d.image_animations.scheduled() && d.image_animations.due(d.animations.now_or_clock()) {
            return true;
        }
        d.animations.active()
    }

    /// Drive the animation clock by hand: from now on, the frame time is
    /// `ms` (milliseconds, any origin) until set again. For tests and for
    /// a host with its own frame clock; by default the clock is wall time.
    pub fn set_animation_time(&mut self, ms: f64) {
        self.inner.borrow_mut().animations.clock = animation::Clock::Manual(ms);
        self.dirty_flag.set(true);
    }

    /// Is there restyle / layout / paint work outstanding right now (including
    /// staged `NodeFlags` a deferred DOM mutation left)? Used by the
    /// [`pump_timed`](Self::pump_timed) settle loop.
    pub(crate) fn has_pending_work(&self) -> bool {
        #[cfg(feature = "script")]
        if self.script.as_ref().is_some_and(|s| s.has_pending_jobs()) {
            return true; // a queued microtask (e.g. componentUpdate) still to run
        }
        let d = self.inner.borrow();
        #[cfg(feature = "script")]
        if d.needs_component_rescan {
            return true;
        }
        if d.has_frame_requests() || d.container_dirty {
            return true;
        }
        #[cfg(feature = "textarea")]
        if !d.mark_ops.is_empty() {
            return true;
        }
        #[cfg(all(feature = "textarea", feature = "script"))]
        if !d.hl_answers.is_empty() {
            return true;
        }
        let (r, l, p) = d.scan_dom_dirty();
        r || l || p
    }

    pub(crate) fn pump_once(&mut self, measure: &mut dyn TextMeasure) -> PumpStats {
        #[cfg(feature = "vtree")]
        self.poll_native_trees(false);
        #[cfg(feature = "table")]
        self.poll_native_tables(false);
        #[cfg(feature = "script")]
        {
            // what the host exposed since (ADR-0213), before any script runs
            self.install_host_exposed();
            if let Some(s) = &self.script {
                s.run_jobs();
            }
        }

        // The host took a registration since this document last looked
        // (ADR-0213): a CSS function, a behavior, a sheet. Rebuild the sheets
        // and restyle everything, which reconciles behaviors too.
        {
            let generation = host::generation();
            let mut d = self.inner.borrow_mut();
            if d.host_generation != generation {
                d.host_generation = generation;
                d.rebuild_stylist();
                d.invalidate_all();
            }
        }

        // A fixed-size image or background only needs paint. Preserve
        // layout unless an intrinsic dimension changed or data landed.
        let completion = self.inner.borrow().poll_resources();
        if let Some(layout) = completion {
            let mut d = self.inner.borrow_mut();
            if layout {
                d.layout_cache.get_mut().clear();
                d.needs_layout = true;
            }
            d.needs_paint = true;
            self.dirty_flag.set(true);
            drop(d);
            self.advance_document_assets();
        }

        // ADR-0054: the *previous* pass's `relayout` found a `container-type`
        // element whose box changed size -- force this pass to redo
        // restyle+layout with the fresh `container_boxes` before it does
        // anything else (same pattern as `poll_resources` above: set outside,
        // consumed by the `do_restyle`/`do_layout` computation just below).
        if std::mem::take(&mut self.inner.borrow_mut().container_dirty) {
            let mut d = self.inner.borrow_mut();
            d.needs_restyle = true;
            d.needs_layout = true;
        }

        // A structural mutation since the last pump may have introduced unknown
        // tags - refresh the candidate set and bind any new components before
        // the reconcile below sees them (ADR-0032).
        #[cfg(feature = "script")]
        if self.inner.borrow().needs_component_rescan {
            {
                let mut d = self.inner.borrow_mut();
                d.needs_component_rescan = false;
                d.rescan_unresolved_tags();
            }
            self.resolve_components();
        }

        let focus = self.interaction.focus;
        let mut stats = PumpStats::default();
        {
            let mut d = self.inner.borrow_mut();
            let image_stamp = host::image_stamp();
            d.resolve_sibling_styles();
            let (dr, dl, dp) = d.scan_dom_dirty();
            let scroll_dirty = std::mem::take(&mut d.scroll_dirty);
            // paint-only subtree invalidations (caret move / blink / value edit)
            let mut paint_dirty = std::mem::take(&mut d.paint_dirty);
            let do_restyle = d.needs_restyle || dr;
            let mut do_layout = d.needs_layout || dl;
            let mut do_paint =
                d.needs_paint || dp || !scroll_dirty.is_empty() || !paint_dirty.is_empty();

            // the subtrees an incremental repaint re-emits: what a scoped
            // restyle changed, an element scroll (empty => full-doc / no info)
            let mut paint_roots: Vec<NodeId> = std::mem::take(&mut d.repaint_buf);
            paint_roots.clear();
            // the subtrees a scoped restyle covered (empty => a full restyle)
            let mut restyled: Vec<NodeId> = Vec::new();

            if do_restyle {
                let t = std::time::Instant::now();
                // Document-level invalidation (load / viewport / media) -> full
                // restyle; a state/attr mutation -> just its subtree(s).
                let roots = if d.needs_restyle {
                    Vec::new()
                } else {
                    d.restyle_roots()
                };
                crate::frame_mark!("style", roots.len(), d.styles.len(), dr, dl);
                #[cfg(feature = "frame-probe")]
                for &root in roots.iter().take(4) {
                    if let Some(b) = d.layout.get(root) {
                        let r = b.border_box;
                        crate::frame_mark!("style_root", r.x, r.y, r.w, r.h);
                    }
                }
                let kind = if roots.is_empty() {
                    let prev = std::mem::take(&mut d.styles);
                    let pseudo = d.restyle(&prev);
                    d.max_style_change(&prev).max(pseudo)
                } else {
                    let mut worst = None;
                    for r in &roots {
                        worst = worst.max(d.restyle_subtree(*r, &mut paint_roots));
                    }
                    // a native control restyled with no style change may
                    // paint from the state that changed (ADR-0173)
                    if d.repaint_roots(&roots, &mut paint_roots) {
                        do_paint = true;
                    }
                    restyled = roots;
                    worst
                };
                // A restyle only forces relayout if geometry-affecting fields
                // actually moved (a visual vs. dimension/model split); a
                // `:hover` that flips `background-color` stays a repaint.
                match kind {
                    Some(rwg_css::ChangeKind::Layout) => {
                        d.layout_cache.get_mut().clear();
                        do_layout = true;
                    }
                    Some(rwg_css::ChangeKind::Paint) => do_paint = true,
                    None => {}
                }
                stats.restyle = t.elapsed();

                // Reconcile native controls against the just-resolved
                // `behavior:` lists (ADR-0031). `restyled` is empty for a
                // full restyle and the touched subtrees for a scoped one -
                // exactly the scope the reconcile wants.
                if d.reconcile_behaviors(&restyled) {
                    d.layout_cache.get_mut().clear();
                    do_layout = true;
                }
                d.sync_dark_scheme();
            }
            let resize = d.views.iter().any(|v| v.resized);
            // Nested windows share DOM ancestry. Rebuild together so replacing
            // an outer view cannot erase its inner view's independent boxes.
            if resize
                && (d.stylist.has_container_queries()
                    || d.views
                        .iter()
                        .any(|v| d.dom.ancestors(v.root).any(|a| d.is_view_root(a))))
            {
                do_layout = true;
            }
            do_paint = do_paint || do_layout || resize;
            // styles change in a pump before its layout (animation frames,
            // restyle): with no layout, the lines' copies may be stale
            // (ADR-0176)
            if !do_layout {
                d.layout.styles_fresh = false;
            }

            if do_layout || resize {
                let t = std::time::Instant::now();
                // A `container-type` element's box changing size (or a
                // container appearing for the first time) sets `d.container_dirty`
                // -- consumed at the *top* of the next `pump_once` call (see
                // there for why not here: this pass's own end-of-function
                // reset below would immediately clobber a flag set now).
                if do_layout {
                    d.relayout(measure);
                } else {
                    d.resize_views(measure, &mut paint_roots);
                }
                // a transition to `auto` measured its end in that layout:
                // lay out again at the frame's value, before painting
                // (ADR-0109)
                if d.measure_auto_ends() {
                    do_layout = true;
                    d.relayout(measure);
                }
                if d.container_dirty {
                    self.dirty_flag.set(true);
                }
                d.collect_sticky();
                stats.layout = t.elapsed();
            }
            // What this pass took on is done: clear it *before* the frame
            // hooks, so whatever a hook changes in the DOM stays marked and
            // is the next pass's work - clearing after paint lost it
            // (frame.md section 8). `needs_paint` is still read below.
            let full_paint = d.needs_paint;
            d.needs_restyle = false;
            d.needs_layout = false;
            d.needs_paint = false;
            d.clear_dom_dirty();
            // what changed after the restyle - a behavior attaching, the
            // dark scheme - is the next pass's restyle (ADR-0199)
            for n in std::mem::take(&mut d.restyle_next) {
                if d.dom.get(n).is_some() {
                    d.dom.mark_restyle_subtree(n);
                    self.dirty_flag.set(true);
                }
            }
            // per-frame hook for every element's behaviors - the one place a
            // control can measure text. After layout, before paint. The focused
            // field recomputes caret / hit geometry (ADR-0038); an unfocused
            // edit field still needs its shaped glyph runs for paint (ADR-0040).
            // `Edit::on_frame` early-outs once shaped unless dirty, so this is
            // O(1) per field in steady state.
            let _ = focus;
            // The roots buffer already lives across frames. Snapshot keys
            // in its spare tail since hooks can touch another control.
            let roots = paint_roots.len();
            paint_roots.extend(d.behaviors.keys().copied());
            for &bn in &paint_roots[roots..] {
                d.run_behavior_frame(bn, measure);
            }
            paint_roots.truncate(roots);
            // repaints an `on_frame` asked for (a control part restyled with
            // its element, ADR-0072) join *this* frame's paint - it runs
            // before paint, after the restyle that caused them
            let late = std::mem::take(&mut d.paint_dirty);
            if !late.is_empty() {
                do_paint = true;
                for s in late {
                    if !paint_dirty.contains(&s) {
                        paint_dirty.push(s);
                    }
                }
            }
            // sticky boxes follow the scroll state (ADR-0174); one stuck to
            // the page moving is past what a page-scroll patch can do
            let sticky_page_moved = d.update_sticky();
            if sticky_page_moved {
                do_paint = true;
            }
            if do_paint {
                let t = std::time::Instant::now();
                // Incremental only when: nothing relayed out, the dirt is purely
                // subtree-scoped (a state/attr restyle and/or an element scroll -
                // not a document-level invalidation or a bare `needs_paint`),
                // and every touched subtree resolves to a span.
                let mut scroll_damage: Option<Rect> = None;
                let can_patch_scroll = !do_layout && !full_paint && !dp && !sticky_page_moved;
                for &s in &scroll_dirty {
                    if d.dom.get(s).is_none() {
                        if !paint_roots.contains(&s) {
                            paint_roots.push(s);
                        }
                        continue;
                    }
                    // Repainting this frame or an ancestor needs the normal
                    // walk. Descendant spans can be spliced after the patch.
                    let overlaps = paint_roots
                        .iter()
                        .chain(paint_dirty.iter())
                        .filter(|&&r| d.dom.get(r).is_some())
                        .any(|&r| r == s || d.dom.ancestors(s).any(|a| a == r));
                    if can_patch_scroll
                        && !overlaps
                        && d.dom.get(s).is_some()
                        && let Some(rect) = d.patch_element_scroll(&mut self.display_list, s)
                    {
                        scroll_damage = Some(scroll_damage.map_or(rect, |old| old.union(rect)));
                    } else if !paint_roots.contains(&s) {
                        paint_roots.push(s);
                    }
                }
                for &s in &paint_dirty {
                    if !paint_roots.contains(&s) {
                        paint_roots.push(s);
                    }
                }
                // A queued repaint can outlive its node (e.g. focus leaves a
                // dynamic dialog, then its close Promise removes it). Check
                // after merging every source and before ancestor/span lookup.
                // A freed root has no current owner/span: conservatively
                // rebuild rather than treating it as view-only page dirt.
                let before_live = paint_roots.len();
                paint_roots.retain(|&r| d.dom.get(r).is_some());
                let removed_root = paint_roots.len() != before_live;
                // what changed inside a view repaints that view, not the
                // page (ADR-0188)
                let mut views_dirty = false;
                let mut page_clean = false;
                if !d.views.is_empty() {
                    let before = paint_roots.len();
                    paint_roots.retain(|&r| d.view_of(r).is_none());
                    views_dirty = paint_roots.len() != before
                        || paint_roots.iter().any(|&r| {
                            d.views
                                .iter()
                                .any(|v| d.dom.ancestors(v.root).any(|a| a == r))
                        });
                    page_clean = before > 0 && paint_roots.is_empty();
                }
                let quiet = !do_layout && !full_paint && !dp && !sticky_page_moved && !removed_root;
                let incremental = if quiet && paint_roots.is_empty() && scroll_damage.is_some() {
                    scroll_damage
                } else if quiet && page_clean {
                    Some(Rect::new(0.0, 0.0, 0.0, 0.0))
                } else if quiet && !paint_roots.is_empty() {
                    d.repaint_incremental(&mut self.display_list, &paint_roots)
                } else {
                    None
                };
                if views_dirty
                    || (incremental.is_none()
                        && !(d.views.is_empty() && self.view_lists.is_empty()))
                {
                    self.view_lists = d.paint_views();
                    stats.views = true;
                }
                crate::frame_mark!(
                    "paint",
                    incremental.is_some(),
                    paint_roots.len(),
                    do_layout,
                    full_paint
                );
                match incremental {
                    Some(rect) => {
                        stats.damage =
                            Some(scroll_damage.map_or(rect, |scroll| scroll.union(rect)));
                        d.wrap_view_transitions(&mut self.display_list, false, &paint_roots);
                    }
                    None => {
                        let (list, at) = d.repaint();
                        if stats.views || self.view_lists.is_empty() {
                            host::finish_images(d.doc_id, image_stamp);
                        }
                        let old = std::mem::replace(&mut self.display_list, list);
                        d.page_transform_at = Some(at);
                        // the fresh list already has the current page offset
                        d.page_scroll_dirty = false;
                        d.wrap_view_transitions(&mut self.display_list, true, &[]);
                        // what differs from the last list (ADR-0259)
                        let now = (d.viewport, d.background());
                        stats.damage =
                            damage_since(&self.display_list, &old, &mut self.painted, now);
                    }
                }
                stats.paint = t.elapsed();
                stats.changed = true;
            }
            d.repaint_buf = paint_roots;
            if d.page_scroll_dirty {
                // a page scroll alone: patch the retained list (ADR-0065)
                let t = std::time::Instant::now();
                if !d.patch_page_scroll(&mut self.display_list) {
                    let (list, at) = d.repaint();
                    self.display_list = list;
                    d.page_transform_at = Some(at);
                }
                d.page_scroll_dirty = false;
                stats.damage = None; // everything moved
                stats.paint += t.elapsed();
                stats.changed = true;
            }
            d.stale_ink.clear();
            // what `ResizeObserver`s see (ADR-0179), delivered after the turn
            #[cfg(feature = "script")]
            if !d.resize_watch.is_empty() {
                d.collect_resizes();
            }
        }
        // behavior actions queued during reconcile / dispatch (ADR-0031), run
        // against the live `Document` with no `inner` borrow held. Anything they
        // dirtied is picked up by the next pass of `pump_timed`'s settle loop.
        self.drain_deferred(false);
        stats
    }

    /// Whether a mutation since the last `pump` needs reconciling. **O(1)** - no
    /// tree walk.
    ///
    /// Check the wake flag, pending tasks and document frame requests,
    /// including queued scroll and paint roots. Only `pump` scans `NodeFlags`
    /// to learn which phases to run.
    pub fn needs_pump(&self) -> bool {
        if self.dirty_flag.get()
            || self.remote.has_pending()
            || self.remote.host_has_resource_done()
        {
            return true;
        }
        #[cfg(feature = "script")]
        if self.script.as_ref().is_some_and(|s| s.has_pending_jobs()) {
            return true; // a scheduled microtask (componentUpdate) needs a frame
        }
        let d = self.inner.borrow();
        #[cfg(all(feature = "vtree", feature = "script"))]
        if d.script_trees.as_ref().is_some_and(|b| {
            let b = b.borrow();
            !b.queue.is_empty() || !b.retired.is_empty()
        }) {
            return true;
        }
        #[cfg(all(feature = "table", feature = "script"))]
        if d.script_tables
            .as_ref()
            .is_some_and(|b| !b.borrow().queue.is_empty())
        {
            return true;
        }
        #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
        if d.image_animations.scheduled() && d.image_animations.due(d.animations.now_or_clock()) {
            return true;
        }
        #[cfg(any(feature = "table", feature = "vtree"))]
        if d.animations
            .thumb
            .is_some_and(|t| t.due <= d.animations.now_or_clock())
        {
            return true;
        }
        d.has_frame_requests() || d.labels_expired()
    }
}

/// The damage of a frame that re-recorded the whole list: where `new`
/// paints differently from `old` (ADR-0259) - `None`, all of it, for the
/// first list, a viewport of another size than `painted`'s (the host
/// redraws all of it anyway), another background under the list (the host
/// paints it, ADR-0250) or a change that covers it.
fn damage_since(
    new: &DisplayList,
    old: &DisplayList,
    painted: &mut (Size, rwg_value::Color),
    now: (Size, rwg_value::Color),
) -> Option<Rect> {
    let same = std::mem::replace(painted, now) == now;
    if old.is_empty() || !same {
        return None;
    }
    let viewport = now.0;
    let d = new.damage_from(old)?;
    let all = Rect::new(0.0, 0.0, viewport.w, viewport.h);
    (d.intersection(all) != Some(all)).then_some(d)
}
