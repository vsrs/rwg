//! Document lifecycle over the existing pump and window close path (ADR-0284).
use super::*;
#[cfg(feature = "script")]
use rwg_value::names::ident;

/// Why a document is being closed or replaced. Exposed as event.reason 0/1/2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UnloadReason {
    Chrome = 0,
    Code = 1,
    Load = 2,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Loading,
    Interactive,
    Complete,
}

pub(crate) struct Lifecycle {
    pub(crate) phase: Phase,
    pub(crate) loaded: bool,
    pub(crate) unloaded: bool,
    /// Final teardown has claimed this page. Kept until the next begin().
    pub(crate) teardown_started: bool,
    pub(crate) ready_pending: bool,
    pub(crate) generation: u64,
    pub(crate) measuring: bool,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            phase: Phase::Complete,
            loaded: false,
            unloaded: false,
            teardown_started: false,
            ready_pending: false,
            generation: 0,
            measuring: false,
        }
    }
}

impl Lifecycle {
    #[cfg(feature = "script")]
    pub(crate) fn ready_state(&self) -> &'static str {
        match self.phase {
            Phase::Loading => ident::LOADING,
            Phase::Interactive => "interactive",
            Phase::Complete => ident::COMPLETE,
        }
    }
    pub(crate) fn begin(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.loaded = true;
        self.unloaded = false;
        self.teardown_started = false;
        self.ready_pending = false;
        self.phase = Phase::Loading;
    }
}

impl Document {
    pub(crate) fn parsed(&mut self) {
        let root = self.inner.borrow().root;
        self.dispatch_event(events::Event::new(EventKind::DocumentParsed, root).not_cancelable());
    }

    pub(crate) fn dispatch_lifecycle_events(&mut self) {
        let (generation, ready, eligible) = {
            let d = self.inner.borrow();
            (
                d.lifecycle.generation,
                d.lifecycle.ready_pending,
                d.lifecycle.loaded
                    && !d.lifecycle.measuring
                    && !d.lifecycle.unloaded
                    && d.initial_ready
                    && d.lifecycle.phase == Phase::Interactive,
            )
        };
        if !eligible {
            return;
        }
        if ready {
            if self.has_pending_work() {
                self.dirty_flag.set(true);
                return;
            }
            self.inner.borrow_mut().lifecycle.ready_pending = false;
            let root = self.inner.borrow().root;
            self.dispatch_event(
                events::Event::new(EventKind::DomContentLoaded, root).not_cancelable(),
            );
        }
        let (root, doc, complete) = {
            let d = self.inner.borrow();
            (
                d.root,
                d.doc_id,
                d.lifecycle.generation == generation
                    && !d.lifecycle.unloaded
                    && d.lifecycle.phase == Phase::Interactive
                    && !d.lifecycle.ready_pending,
            )
        };
        if complete && !self.has_pending_work() && host::pending_resources(doc) == 0 {
            self.inner.borrow_mut().lifecycle.phase = Phase::Complete;
            self.dispatch_event(
                events::Event::new(EventKind::DocumentComplete, root).not_cancelable(),
            );
        }
    }

    /// Ask the current document before replacement. A veto leaves its DOM,
    /// resources and subscriptions intact. load_html remains the force path.
    pub fn request_load_html(&mut self, src: &str) -> bool {
        if !self.request_unload(UnloadReason::Load) {
            return false;
        }
        self.load_html(src);
        true
    }

    pub(crate) fn request_unload(&mut self, reason: UnloadReason) -> bool {
        let d = self.inner.borrow();
        if !d.lifecycle.loaded || d.lifecycle.unloaded {
            return true;
        }
        let root = d.root;
        drop(d);
        !self.dispatch_event(
            events::Event::new(EventKind::DocumentCloseRequest, root)
                .with_data(events::EventData::DocumentUnload(reason)),
        )
    }

    /// Finish the page before replacement or destruction: send unload once,
    /// detach native behaviors and script components, then clear page work
    /// and resources. Native hosts call this on forced destruction too.
    /// Idempotent; never called from Drop. Async hooks are not awaited.
    pub fn finish_unload(&mut self, reason: UnloadReason) {
        let (root, generation, notify) = {
            let mut d = self.inner.borrow_mut();
            if d.lifecycle.teardown_started
                || !d.lifecycle.loaded && d.behaviors.is_empty() && d.deferred.is_empty()
            {
                return;
            }
            let notify = d.lifecycle.loaded && !d.lifecycle.unloaded;
            d.lifecycle.unloaded = true;
            d.lifecycle.ready_pending = false;
            (d.root, d.lifecycle.generation, notify)
        };
        #[cfg(feature = "system-dialogs")]
        {
            let id = self.inner.borrow().doc_id;
            system_dialogs::cancel_document(id);
        }
        if notify {
            self.dispatch_event(
                events::Event::new(EventKind::DocumentUnload, root)
                    .with_data(events::EventData::DocumentUnload(reason))
                    .not_cancelable(),
            );
        }
        {
            let mut d = self.inner.borrow_mut();
            // A deferred unload listener may already have finished this page
            // and navigated. Never tear down the replacement's controllers.
            if d.lifecycle.generation != generation || d.lifecycle.teardown_started {
                return;
            }
            d.lifecycle.teardown_started = true;
            d.detach_page_behaviors();
        }
        #[cfg(all(feature = "table", feature = "script"))]
        self.detach_script_tables();
        #[cfg(all(feature = "vtree", feature = "script"))]
        self.detach_script_trees();
        #[cfg(feature = "script")]
        if let Some(script) = &self.script {
            // Deliver all script cleanup before native deferred work can
            // navigate again. No DocInner borrow is held across user JS.
            if let Err(error) = script.detach_page_components() {
                self.diagnostics.emit(Diagnostic::new(
                    DiagnosticLevel::Error,
                    "engine.component",
                    format!("page component detach: {error}"),
                ));
            }
        }
        self.drain_deferred(false);
        let doc = {
            let mut d = self.inner.borrow_mut();
            if d.lifecycle.generation != generation {
                return;
            }
            d.external_styles = None;
            d.resources_loaded.set(None);
            d.animations.clear();
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            d.image_animations.clear();
            d.doc_id
        };
        #[cfg(feature = "script")]
        {
            self.script_queue = None;
            if let Some(script) = &self.script {
                script.clear_page_listeners();
            }
        }
        host::release_resources(doc);
    }
}
