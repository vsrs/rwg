//! [`DocumentRemote`]: run code against a [`Document`] from any thread
//! (ADR-0061).
//!
//! A `Document` is single-threaded (`Rc`/`RefCell` throughout), but the
//! things that feed it often aren't: a log file indexed on a background
//! thread, a network client, a file watcher. A `DocumentRemote` is the one
//! `Send + Sync + Clone` handle such code holds. [`DocumentRemote::post`]
//! queues a closure and wakes the host (the same waker resource loading
//! uses, [`crate::host::set_waker`]); the closure runs on the
//! UI thread at the start of the next [`Document::pump_timed`], *before*
//! that frame decides what to restyle / relayout / repaint - so a posted
//! `doc.request_paint(node)` lands in the same frame.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::Document;
use crate::host::HostShared;

type Task = Box<dyn FnOnce(&mut Document) + Send>;

/// State shared between a `Document` and all of its remotes.
pub(crate) struct RemoteShared {
    tasks: Mutex<Vec<Task>>,
    /// set by `post`, cleared by `drain` - lets `needs_pump` stay a plain
    /// atomic load instead of taking the mutex on every idle poll
    pending: AtomicBool,
    /// cleared when the `Document` drops; `post` then refuses
    alive: AtomicBool,
    /// the host's waker, whenever the platform sets it
    host: Arc<HostShared>,
}

impl RemoteShared {
    pub(crate) fn new(host: Arc<HostShared>) -> Arc<Self> {
        Arc::new(RemoteShared {
            tasks: Mutex::new(Vec::new()),
            pending: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            host,
        })
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.load(Ordering::Acquire)
    }

    /// A resource load finished on a worker and isn't drained yet
    /// (ADR-0215): some document's pump should take it.
    pub(crate) fn host_has_resource_done(&self) -> bool {
        self.host.has_resource_done()
    }

    /// Take every queued task (in posting order). Tasks posted while the
    /// returned batch runs wait for the next drain.
    pub(crate) fn drain(&self) -> Vec<Task> {
        if !self.has_pending() {
            return Vec::new();
        }
        let mut q = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        self.pending.store(false, Ordering::Release);
        std::mem::take(&mut *q)
    }

    pub(crate) fn shut_down(&self) {
        let dropped = {
            let mut queue = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            self.alive.store(false, Ordering::Release);
            self.pending.store(false, Ordering::Release);
            std::mem::take(&mut *queue)
        };
        // Destructors may post to this remote again.
        drop(dropped);
    }
}

/// A thread-safe handle to a [`Document`] (ADR-0061). Obtained from
/// [`Document::remote`]; cheap to clone.
///
/// A `Document` is single-threaded (`Rc`/`RefCell` throughout), but the
/// things that feed it often aren't: a log file indexed on a background
/// thread, a network client, a file watcher. [`DocumentRemote::post`] queues
/// a closure and wakes the host (the same waker resource loading uses,
/// [`crate::host::set_waker`]); the closure runs on the UI
/// thread at the start of the next [`Document::pump_timed`], *before* that
/// frame decides what to restyle / relayout / repaint - so a posted
/// `doc.request_paint(node)` lands in the same frame.
#[derive(Clone)]
pub struct DocumentRemote {
    shared: Arc<RemoteShared>,
}

impl DocumentRemote {
    pub(crate) fn new(shared: Arc<RemoteShared>) -> Self {
        DocumentRemote { shared }
    }

    /// Queue `f` to run on the UI thread with `&mut Document` at the start
    /// of the next pump, and wake the host. Tasks run in posting order.
    /// Returns `false` (and drops `f` unrun) once the document is gone.
    pub fn post(&self, f: impl FnOnce(&mut Document) + Send + 'static) -> bool {
        let wake = {
            let mut q = self.shared.tasks.lock().unwrap_or_else(|e| e.into_inner());
            if !self.is_alive() {
                return false;
            }
            let wake = q.is_empty();
            q.push(Box::new(f));
            self.shared.pending.store(true, Ordering::Release);
            wake
        };
        // drain takes the whole queue. A concurrent post after that
        // handoff starts a new batch, even while the old tasks run.
        if wake {
            self.shared.host.wake();
        }
        true
    }

    /// `false` once the `Document` this remote belongs to has been dropped.
    pub fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for DocumentRemote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentRemote")
            .field("alive", &self.is_alive())
            .finish_non_exhaustive()
    }
}
