//! URL resource loading wired into the pump (ADR-0041), shared by every
//! document of the host (ADR-0215). `rwg-resources` itself is blocking and
//! knows nothing about threads; this module is the *only* place that runs it
//! off the UI thread and gets results back.
//!
//! [`WorkerPool`] is a small, fixed-size, dependency-free thread pool (the
//! standard "shared receiver behind a mutex" shape). [`ResourceCache`] -
//! one per host ([`crate::host`]) - dispatches
//! [`rwg_resources::ResourceLoader::get`] onto it, one load per URL whichever
//! documents ask, keeps every outcome and decoded image by URL with the
//! documents that used it, and evicts what no live document uses (on a
//! window closing, and past the size limit). It follows HTTP's caching
//! rules (ADR-0227): a stale response is asked about again when a document
//! first uses it, served as it is meanwhile; a `no-store` one goes when
//! nothing uses it.
//!
//! The worker side touches only `Send + Sync` data (`Arc<ResourceLoader>`,
//! `Url`, `Response`, `LoadError`, the host's [`HostShared`]) - never the
//! single-threaded engine state.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rwg_diagnostics::{Diagnostic, DiagnosticLevel, Diagnostics};
use rwg_resources::{
    CachePolicy, LoadError, ResourceLoader, ResourceLoaderBuilder, Response, Revalidated,
    SchemeHandler, Url,
};
use smallvec::SmallVec;

use crate::host::{DocId, HostShared};

/// Called from a worker thread right after a load result is queued (and
/// from [`crate::DocumentRemote::post`]), so a host whose event loop
/// *blocks* waiting for input (Win32 `GetMessageW`, ADR-0041) can post
/// itself a wake-up message instead of only noticing the result on the next
/// unrelated input event. Set by the platform ([`crate::host::set_waker`]).
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Worker threads dedicated to resource loading. Small: this is for a
/// handful of concurrent `background-image`/`<img>` loads, not a general
/// task pool.
const POOL_THREADS: usize = 4;

/// What the cache may hold before it evicts what no live document uses
/// (ADR-0215).
pub(crate) const DEFAULT_CACHE_LIMIT: usize = 64 << 20;

type Job = Box<dyn FnOnce() + Send>;

/// A fixed-size pool of worker threads pulling from one shared job queue.
/// Dropping it closes the queue; each worker's `recv()` then returns `Err`
/// and it ends. Not joined: the pool lives in the UI thread's host, and
/// when that is the main thread its thread-locals drop as the process
/// exits - on Windows after `ExitProcess` has ended the workers, where a
/// join panics and aborts the process.
struct WorkerPool {
    tx: Sender<Job>,
}

impl WorkerPool {
    fn new(n: usize) -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..n {
            let rx = Arc::clone(&rx);
            std::thread::spawn(move || {
                loop {
                    // Lock only long enough to pull one job, so workers don't
                    // serialize on holding the receiver while they run it.
                    let job = rx.lock().expect("resource pool mutex poisoned").recv();
                    match job {
                        Ok(job) => job(),
                        Err(_) => break, // sender dropped - pool is shutting down
                    }
                }
            });
        }
        WorkerPool { tx }
    }

    fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        // A closed receiver (all workers panicked) drops the job silently
        // rather than panicking the caller - a lost resource load just
        // never completes, same as a 404.
        let _ = self.tx.send(Box::new(job));
    }
}

/// The result of loading one URL.
#[derive(Clone)]
pub enum ResourceState {
    Loading,
    /// Shared snapshot. A revalidation can publish a newer snapshot.
    Ready(Arc<Response>),
    Failed(LoadError),
}

impl ResourceState {
    pub fn ready(&self) -> Option<&Response> {
        match self {
            ResourceState::Ready(r) => Some(r),
            _ => None,
        }
    }
}

/// Shared decoded pixels or an outstanding conversion of cached raw data.
#[derive(Clone)]
enum ImageEntry {
    Decoding,
    Ready(rwg_gfx::ImageHandle),
    #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
    Animated(Arc<rwg_image::AnimatedImage>),
    Failed,
}

impl ImageEntry {
    fn handle(&self) -> Option<rwg_gfx::ImageHandle> {
        match self {
            ImageEntry::Ready(h) => Some(h.clone()),
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            ImageEntry::Animated(animation) => Some(animation.frames[0].image.clone()),
            ImageEntry::Failed | ImageEntry::Decoding => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Usage {
    Data,
    Paint,
    Intrinsic,
}

struct User {
    doc: DocId,
    touched: u64,
    data: bool,
    intrinsic: bool,
}

impl ImageEntry {
    fn decode(bytes: &[u8]) -> Result<Self, String> {
        rwg_image::decode(bytes)
            .map(|img| Self::Ready(rwg_gfx::ImageHandle(Arc::new(img))))
            .map_err(|e| e.to_string())
    }

    fn bytes(&self) -> usize {
        match self {
            Self::Ready(h) => h.0.rgba.len(),
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            Self::Animated(animation) => animation.decoded_bytes(),
            Self::Failed | Self::Decoding => 0,
        }
    }

    fn size(&self) -> Option<(u32, u32)> {
        self.handle().map(|h| (h.0.width, h.0.height))
    }
}

/// One URL in the cache.
struct Entry {
    /// Identifies this incarnation even when the URL is purged and reused.
    generation: u64,
    state: ResourceState,
    image: Option<ImageEntry>,
    /// the response's bytes plus the decoded image's `w x h x 4`
    bytes: usize,
    /// [`ResourceCache::clock`] when a document last asked
    last_use: u64,
    /// the documents that asked since their last `load_html`
    users: SmallVec<[User; 2]>,
    /// when its response came, or was last found unchanged (ADR-0227)
    received: Instant,
    /// asked about again: whether it changed
    revalidating: bool,
}

/// What a worker sends back for a URL.
enum OutcomeKind {
    Decoded(Arc<Response>),
    Loaded(Result<Response, LoadError>),
    /// a stale response asked about again (ADR-0227)
    Revalidated(Result<Revalidated, LoadError>),
}

/// Decode on the loading worker. A URL first requested as raw data may
/// need a separate conversion later, keyed by its exact response.
struct Outcome {
    kind: OutcomeKind,
    image: Option<Result<ImageEntry, String>>,
}

impl Outcome {
    fn new(kind: OutcomeKind, image: bool) -> Self {
        let response = match &kind {
            OutcomeKind::Loaded(Ok(r)) | OutcomeKind::Revalidated(Ok(Revalidated::Modified(r))) => {
                Some(r)
            }
            OutcomeKind::Decoded(r) => Some(r.as_ref()),
            _ => None,
        };
        let image = response.and_then(|r| {
            #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
            if let Some(decoded) = rwg_image::decode_animation(&r.bytes) {
                return Some(
                    decoded
                        .map(|a| {
                            if a.frames.len() == 1 {
                                ImageEntry::Ready(a.frames[0].image.clone())
                            } else {
                                ImageEntry::Animated(Arc::new(a))
                            }
                        })
                        .map_err(|e| e.to_string()),
                );
            }
            image.then(|| ImageEntry::decode(&r.bytes))
        });
        Self { kind, image }
    }
}

impl Entry {
    fn touch(&mut self, doc: DocId, now: u64, usage: Usage) -> bool {
        self.last_use = now;
        if let Some(u) = self.users.iter_mut().find(|u| u.doc == doc) {
            u.touched = now;
            u.data |= usage == Usage::Data;
            u.intrinsic |= usage == Usage::Intrinsic;
            return false;
        }
        self.users.push(User {
            doc,
            touched: now,
            data: usage == Usage::Data,
            intrinsic: usage == Usage::Intrinsic,
        });
        true
    }
}

/// The host's loader, worker pool and cache (ADR-0215). UI thread only;
/// owned by [`crate::host::Host`].
pub(crate) struct ResourceCache {
    /// the registrations so far; a late one drops `loader`, rebuilt from
    /// here on the next request (ADR-0213)
    builder: ResourceLoaderBuilder,
    loader: Option<Arc<ResourceLoader>>,
    /// started by the first request
    pool: Option<WorkerPool>,
    tx: Sender<(Url, u64, Outcome)>,
    rx: Receiver<(Url, u64, Outcome)>,
    entries: HashMap<Url, Entry>,
    /// Loading subscriptions, counted once per URL and document (ADR-0284).
    pending: HashMap<DocId, usize>,
    /// the sum of the entries' `bytes`
    bytes: usize,
    limit: usize,
    /// bumped on every use, for least-recently-used eviction
    clock: u64,
    /// over the limit with nothing to evict, and said so
    warned: bool,
}

impl ResourceCache {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        ResourceCache {
            builder: ResourceLoaderBuilder::new(),
            loader: None,
            pool: None,
            tx,
            rx,
            entries: HashMap::new(),
            pending: HashMap::new(),
            bytes: 0,
            limit: DEFAULT_CACHE_LIMIT,
            clock: 0,
            warned: false,
        }
    }

    /// Register a handler for `scheme`, overriding any built-in default for
    /// it. Loads already dispatched finish with the loader they started with.
    pub(crate) fn register(&mut self, handler: impl SchemeHandler + 'static) {
        self.builder.register(handler);
        self.loader = None;
    }

    fn tick(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Start a load for `url` on the pool.
    fn request(&mut self, url: Url, shared: &Arc<HostShared>, image: bool) {
        self.dispatch(url, shared, move |loader, url| {
            Outcome::new(OutcomeKind::Loaded(loader.get(url)), image)
        });
    }

    /// Ask whether `url`, cached under `rules`, changed (ADR-0227).
    fn request_revalidation(&mut self, url: Url, rules: CachePolicy, shared: &Arc<HostShared>) {
        let image = self.entries[&url].image.is_some();
        self.dispatch(url, shared, move |loader, url| {
            Outcome::new(
                OutcomeKind::Revalidated(loader.revalidate(url, &rules)),
                image,
            )
        });
    }

    /// Run `job` for `url` on the pool and send its outcome back.
    fn dispatch(
        &mut self,
        url: Url,
        shared: &Arc<HostShared>,
        job: impl FnOnce(&ResourceLoader, &Url) -> Outcome + Send + 'static,
    ) {
        let loader = Arc::clone(
            self.loader
                .get_or_insert_with(|| Arc::new(self.builder.clone().build())),
        );
        let pool = self
            .pool
            .get_or_insert_with(|| WorkerPool::new(POOL_THREADS));
        let tx = self.tx.clone();
        let generation = self.entries[&url].generation;
        let shared = Arc::clone(shared);
        pool.spawn(move || {
            let outcome = job(&loader, &url);
            let _ = tx.send((url, generation, outcome));
            // Wake the host *after* the result is in the channel, so a
            // drain triggered by the wake-up is guaranteed to see it.
            shared.resource_done();
        });
    }

    /// The entry for `url`, used by `doc` now; a load starts the first time
    /// any document asks. A document using a stale response for the first
    /// time since its page loaded asks whether it changed, and has it as it
    /// is meanwhile (ADR-0227).
    fn entry(
        &mut self,
        doc: DocId,
        url: &Url,
        shared: &Arc<HostShared>,
        usage: Usage,
    ) -> &mut Entry {
        let now = self.tick();
        if let Some(e) = self.entries.get_mut(url) {
            let stale = match &e.state {
                ResourceState::Ready(r)
                    if !e.revalidating
                        && !e.users.iter().any(|u| u.doc == doc)
                        && r.cache.is_stale(e.received.elapsed()) =>
                {
                    Some(r.cache.clone())
                }
                _ => None,
            };
            if let Some(rules) = stale {
                e.revalidating = true;
                self.request_revalidation(url.clone(), rules, shared);
            }
        } else {
            self.entries.insert(
                url.clone(),
                Entry {
                    generation: now,
                    state: ResourceState::Loading,
                    image: None,
                    bytes: 0,
                    last_use: now,
                    users: SmallVec::new(),
                    received: Instant::now(),
                    revalidating: false,
                },
            );
            self.request(url.clone(), shared, usage != Usage::Data);
        }
        let e = self.entries.get_mut(url).expect("just inserted");
        if e.touch(doc, now, usage) && matches!(e.state, ResourceState::Loading) {
            *self.pending.entry(doc).or_default() += 1;
        }
        e
    }

    pub(crate) fn pending(&self, doc: DocId) -> usize {
        self.pending.get(&doc).copied().unwrap_or(0)
    }

    pub(crate) fn prefetch(
        &mut self,
        doc: DocId,
        url: &Url,
        shared: &Arc<HostShared>,
        usage: Usage,
    ) {
        self.entry(doc, url, shared, usage);
    }

    /// The state of `url` for `doc`.
    pub(crate) fn state(
        &mut self,
        doc: DocId,
        url: &Url,
        shared: &Arc<HostShared>,
    ) -> ResourceState {
        self.entry(doc, url, shared, Usage::Data).state.clone()
    }

    /// Look only at the decoder result. Reading a DOM property must not
    /// subscribe to a URL, start a load or prolong the life of a cache entry.
    pub(crate) fn image_size(&self, url: &Url) -> Option<(u32, u32)> {
        let entry = self.entries.get(url)?;
        match (&entry.state, &entry.image) {
            (ResourceState::Failed(_), _) | (_, Some(ImageEntry::Failed)) => Some((0, 0)),
            (_, image) => image.as_ref()?.size(),
        }
    }

    /// A cache miss never runs a decoder on the UI thread.
    pub(crate) fn image(
        &mut self,
        doc: DocId,
        url_str: &str,
        shared: &Arc<HostShared>,
        usage: Usage,
    ) -> Option<rwg_gfx::ImageHandle> {
        let url = Url::parse(url_str).ok()?;
        let e = self.entry(doc, &url, shared, usage);
        if let Some(image) = &e.image {
            return image.handle();
        }
        if let ResourceState::Ready(resp) = &e.state {
            let response = Arc::clone(resp);
            e.image = Some(ImageEntry::Decoding);
            self.dispatch(url, shared, move |_, _| {
                Outcome::new(OutcomeKind::Decoded(response), true)
            });
        }
        None
    }

    #[cfg(any(feature = "animated-gif", feature = "animated-webp"))]
    pub(crate) fn animation(&self, url: &str) -> Option<Arc<rwg_image::AnimatedImage>> {
        let url = Url::parse(url).ok()?;
        match self.entries.get(&url)?.image.as_ref()? {
            ImageEntry::Animated(animation) => Some(Arc::clone(animation)),
            _ => None,
        }
    }

    /// Cache each completion and notify its users. A result for a URL no longer cached (it
    /// was purged while in flight) is dropped. A revalidation found
    /// unchanged only makes the response fresh again; found changed, it
    /// replaces it, its decoded image dropped, and its documents repaint
    /// with the new one; failed, it keeps what it has (ADR-0227).
    pub(crate) fn drain_ready(
        &mut self,
        diagnostics: &Diagnostics,
        mut notify: impl FnMut(DocId, bool),
    ) {
        while let Ok((url, generation, outcome)) = self.rx.try_recv() {
            let Some(e) = self
                .entries
                .get_mut(&url)
                .filter(|e| e.generation == generation)
            else {
                continue;
            };
            let was_loading = matches!(e.state, ResourceState::Loading);
            let old_size = e.image.as_ref().and_then(ImageEntry::size);
            let conversion = matches!(outcome.kind, OutcomeKind::Decoded(_));
            let replaced = match outcome.kind {
                OutcomeKind::Decoded(response) => {
                    let ResourceState::Ready(r) = &e.state else {
                        continue;
                    };
                    // A concurrent 304 can replace metadata via make_mut.
                    // Keep the new headers. A 200 replaces the image slot.
                    if !matches!(e.image, Some(ImageEntry::Decoding))
                        || (!Arc::ptr_eq(r, &response) && r.bytes != response.bytes)
                    {
                        continue;
                    }
                    Some(ResourceState::Ready(Arc::clone(r)))
                }
                OutcomeKind::Loaded(result) => Some(match result {
                    Ok(resp) => ResourceState::Ready(Arc::new(resp)),
                    Err(e) => ResourceState::Failed(e),
                }),
                OutcomeKind::Revalidated(result) => {
                    e.revalidating = false;
                    match result {
                        Ok(Revalidated::NotModified(rules)) => {
                            if let ResourceState::Ready(r) = &mut e.state {
                                Arc::make_mut(r).cache = rules;
                            }
                            e.received = Instant::now();
                            None
                        }
                        Ok(Revalidated::Modified(resp)) => {
                            Some(ResourceState::Ready(Arc::new(resp)))
                        }
                        Err(_) => None,
                    }
                }
            };
            let Some(state) = replaced else { continue };
            // a replaced response's bytes and decoded image go
            self.bytes -= e.bytes;
            e.bytes = state.ready().map_or(0, |r| r.bytes.len());
            e.image = None;
            if let Some(decoded) = outcome.image {
                let image = decoded.unwrap_or_else(|error| {
                    diagnostics.emit(Diagnostic::new(
                        DiagnosticLevel::Warn,
                        "engine.image",
                        error,
                    ));
                    ImageEntry::Failed
                });
                e.bytes += image.bytes();
                e.image = Some(image);
            }
            self.bytes += e.bytes;
            e.state = state;
            if !conversion {
                e.received = Instant::now();
            }
            let resized = old_size != e.image.as_ref().and_then(ImageEntry::size);
            for user in &e.users {
                let u = user.doc;
                if was_loading && let Some(count) = self.pending.get_mut(&u) {
                    *count -= 1;
                    if *count == 0 {
                        self.pending.remove(&u);
                    }
                }
                notify(u, user.data || (user.intrinsic && resized));
            }
        }
        self.enforce_limit(diagnostics);
    }

    #[cfg(test)]
    fn drain(&mut self, diagnostics: &Diagnostics) -> SmallVec<[DocId; 4]> {
        let mut waiting = SmallVec::new();
        self.drain_ready(diagnostics, |u, _| {
            if !waiting.contains(&u) {
                waiting.push(u);
            }
        });
        waiting
    }

    pub(crate) fn stamp(&self) -> u64 {
        self.clock
    }

    /// The full paint revisited every live image, including images that
    /// are still loading. A partial paint cannot establish that fact.
    pub(crate) fn finish_images(&mut self, doc: DocId, start: u64, diagnostics: &Diagnostics) {
        if self.entries.is_empty() {
            return;
        }
        let mut freed = 0;
        self.entries.retain(|_, e| {
            if matches!(e.state, ResourceState::Loading) {
                return true;
            }
            e.users
                .retain(|u| u.doc != doc || u.data || u.touched > start);
            if e.users.is_empty() && matches!(&e.state, ResourceState::Ready(r) if r.cache.no_store)
            {
                freed += e.bytes;
                return false;
            }
            true
        });
        self.bytes -= freed;
        self.enforce_limit(diagnostics);
    }

    /// `doc` no longer uses what it asked for: it was dropped, or loaded a
    /// new page. A `no-store` response nothing uses any more goes
    /// (ADR-0227).
    pub(crate) fn release(&mut self, doc: DocId) {
        self.pending.remove(&doc);
        let mut freed = 0;
        self.entries.retain(|_, e| {
            e.users.retain(|u| u.doc != doc);
            let keep = !e.users.is_empty()
                || !matches!(&e.state, ResourceState::Ready(r) if r.cache.no_store);
            if !keep {
                freed += e.bytes;
            }
            keep
        });
        self.bytes -= freed;
    }

    /// Drop every entry no live document uses (a window closed, ADR-0215).
    pub(crate) fn purge_unused(&mut self) {
        let mut freed = 0;
        self.entries.retain(|_, e| {
            let keep = !e.users.is_empty();
            if !keep {
                freed += e.bytes;
            }
            keep
        });
        self.bytes -= freed;
    }

    pub(crate) fn set_limit(&mut self, bytes: usize, diagnostics: &Diagnostics) {
        self.limit = bytes;
        self.enforce_limit(diagnostics);
    }

    /// Over the limit: evict the least recently used entries no live
    /// document uses until under it. Never what a live document uses - its
    /// page would load it again.
    fn enforce_limit(&mut self, diagnostics: &Diagnostics) {
        if self.bytes <= self.limit {
            self.warned = false;
            return;
        }
        let mut unused: Vec<(u64, Url)> = self
            .entries
            .iter()
            .filter(|(_, e)| e.users.is_empty() && e.bytes > 0)
            .map(|(u, e)| (e.last_use, u.clone()))
            .collect();
        unused.sort_unstable_by_key(|(t, _)| *t);
        for (_, url) in unused {
            if self.bytes <= self.limit {
                break;
            }
            if let Some(e) = self.entries.remove(&url) {
                self.bytes -= e.bytes;
            }
        }
        if self.bytes > self.limit && !self.warned {
            self.warned = true;
            diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Warn,
                "engine.resources",
                format!(
                    "resource cache holds {} bytes, over its limit of {}, all of it in use",
                    self.bytes, self.limit
                ),
            ));
        }
    }

    /// (entries, bytes), for tests.
    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize) {
        (self.entries.len(), self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_resources::testing::StaticSchemeHandler;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    fn cache_with(urls: &[(&str, &[u8])]) -> (ResourceCache, Arc<HostShared>) {
        let mut handler = StaticSchemeHandler::new(["app"]);
        for (url, bytes) in urls {
            handler = handler.with(url, bytes.to_vec(), Some("text/plain"));
        }
        let mut cache = ResourceCache::new();
        cache.register(handler);
        (cache, HostShared::new())
    }

    /// Drain until `n` results came back or 5 s passed - the pool runs on
    /// real threads, so a drain right after a request can race the worker.
    fn drain_until(cache: &mut ResourceCache, n: usize) -> Vec<DocId> {
        let diag = Diagnostics::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        let mut done = 0;
        while done < n && Instant::now() < deadline {
            let before = cache.loaded();
            got.extend(cache.drain(&diag));
            done += cache.loaded() - before;
            std::thread::yield_now();
        }
        got
    }

    impl ResourceCache {
        fn loaded(&self) -> usize {
            self.entries
                .values()
                .filter(|e| !matches!(e.state, ResourceState::Loading))
                .count()
        }
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn a_load_is_delivered_to_every_document_waiting_for_it() {
        let (mut cache, shared) = cache_with(&[("app:///a.txt", b"hello")]);
        let a = url("app:///a.txt");
        assert!(matches!(
            cache.state(1, &a, &shared),
            ResourceState::Loading
        ));
        // a second document asks while it's in flight: no second load
        assert!(matches!(
            cache.state(2, &a, &shared),
            ResourceState::Loading
        ));
        let waiting = drain_until(&mut cache, 1);
        assert_eq!(waiting, vec![1, 2]);
        assert_eq!(cache.state(2, &a, &shared).ready().unwrap().bytes, b"hello");
        assert_eq!(cache.stats(), (1, 5));
    }

    #[test]
    fn a_late_result_cannot_replace_a_new_request_for_the_same_url() {
        let (mut cache, shared) = cache_with(&[("app:///a", b"new")]);
        let a = url("app:///a");
        cache.state(1, &a, &shared);
        // Hold the first completion until the replacement has been delivered.
        let stale = cache.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        cache.release(1);
        cache.purge_unused();
        cache.state(2, &a, &shared);
        assert_eq!(drain_until(&mut cache, 1), [2]);
        let snapshot = cache.state(2, &a, &shared);
        cache.tx.send(stale).unwrap();
        assert!(cache.drain(&Diagnostics::default()).is_empty());
        let again = cache.state(2, &a, &shared);
        assert!(std::ptr::eq(
            snapshot.ready().unwrap(),
            again.ready().unwrap()
        ));
        assert_eq!(cache.pending(2), 0);
        assert_eq!(cache.stats(), (1, 3));
    }

    #[test]
    fn the_waker_fires_once_the_result_is_queued() {
        let (mut cache, shared) = cache_with(&[("app:///a.txt", b"hello")]);
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&calls);
        shared.set_waker(Some(Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        })));
        cache.state(1, &url("app:///a.txt"), &shared);
        let deadline = Instant::now() + Duration::from_secs(5);
        while calls.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(shared.take_resource_done(), "the pending flag is set too");
    }

    #[test]
    fn a_purge_drops_what_no_document_uses() {
        let (mut cache, shared) = cache_with(&[("app:///a", b"aa"), ("app:///b", b"bbb")]);
        cache.state(1, &url("app:///a"), &shared);
        cache.state(2, &url("app:///b"), &shared);
        drain_until(&mut cache, 2);
        assert_eq!(cache.stats(), (2, 5));
        cache.release(2);
        cache.purge_unused();
        assert_eq!(cache.stats(), (1, 2));
        // a result for a URL purged while in flight is dropped
        shared.take_resource_done();
        cache.state(3, &url("app:///b"), &shared);
        cache.release(3);
        cache.purge_unused();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !shared.take_resource_done() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(cache.drain(&Diagnostics::default()).is_empty());
        assert_eq!(cache.stats(), (1, 2));
    }

    #[test]
    fn image_subscriptions_expire_independently_of_data_and_other_documents() {
        let (mut cache, shared) = cache_with(&[("app:///x", b"invalid")]);
        let a = url("app:///x");
        cache.prefetch(1, &a, &shared, Usage::Paint);
        cache.prefetch(2, &a, &shared, Usage::Paint);
        let mut layout = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while cache.pending(1) > 0 && Instant::now() < deadline {
            cache.drain_ready(&Diagnostics::default(), |_, changed| layout |= changed);
            std::thread::yield_now();
        }
        assert!(!layout);
        assert!(matches!(cache.entries[&a].image, Some(ImageEntry::Failed)));
        let stamp = cache.stamp();
        cache.image(1, a.as_str(), &shared, Usage::Paint);
        for id in [1, 2] {
            cache.finish_images(id, stamp, &Diagnostics::default());
        }
        assert_eq!(cache.entries[&a].users.len(), 1);
        assert_eq!(cache.entries[&a].users[0].doc, 1);
        cache.state(3, &a, &shared);
        for id in [1, 3] {
            cache.finish_images(id, cache.stamp(), &Diagnostics::default());
        }
        cache.purge_unused();
        assert_eq!(cache.entries[&a].users[0].doc, 3);
        cache.release(3);
        cache.purge_unused();
        assert_eq!(cache.stats(), (0, 0));
    }

    #[test]
    fn over_the_limit_the_oldest_unused_entries_go_first() {
        let (mut cache, shared) = cache_with(&[
            ("app:///a", b"1234"),
            ("app:///b", b"1234"),
            ("app:///c", b"1234"),
        ]);
        for (doc, u) in [(1, "app:///a"), (2, "app:///b"), (3, "app:///c")] {
            cache.state(doc, &url(u), &shared);
        }
        drain_until(&mut cache, 3);
        cache.release(1);
        cache.release(2);
        // `b` used again after `a`: `a` is the older
        cache.state(4, &url("app:///b"), &shared);
        cache.release(4);
        let diag = Diagnostics::default();
        cache.set_limit(8, &diag);
        assert_eq!(cache.stats(), (2, 8));
        assert!(cache.entries.contains_key(&url("app:///b")));
        // what live documents use stays, whatever the limit
        cache.set_limit(0, &diag);
        assert_eq!(cache.stats(), (1, 4));
        assert!(cache.entries.contains_key(&url("app:///c")));
    }

    /// A cache loading `http://x/...` through a mock HTTP client.
    fn http_cache(
        client: &Arc<rwg_resources::testing::MockHttpClient>,
    ) -> (ResourceCache, Arc<HostShared>) {
        let mut cache = ResourceCache::new();
        cache.register(rwg_resources::HttpSchemeHandler::new(Arc::clone(client)));
        (cache, HostShared::new())
    }

    /// Drain until `url` isn't being loaded or asked about, or 5 s passed;
    /// the documents to repaint.
    fn settle(cache: &mut ResourceCache, url: &Url) -> Vec<DocId> {
        let diag = Diagnostics::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        loop {
            got.extend(cache.drain(&diag));
            let busy = cache
                .entries
                .get(url)
                .is_some_and(|e| e.revalidating || matches!(e.state, ResourceState::Loading));
            if !busy || Instant::now() >= deadline {
                return got;
            }
            std::thread::yield_now();
        }
    }

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// HTTP's caching rules (ADR-0227): a fresh response is reused by
    /// another document and by its own next page; a stale one is asked
    /// about when a document first uses it, served as it is meanwhile -
    /// unchanged it stays and nothing repaints, changed it's replaced and
    /// its documents repaint; a document asking again isn't a new use.
    #[test]
    fn http_responses_are_reused_while_fresh_and_asked_about_when_stale() {
        use rwg_resources::testing::MockHttpClient;
        let client = Arc::new(
            MockHttpClient::new()
                .with_headers(
                    "http://x/fresh",
                    200,
                    b"f".to_vec(),
                    headers(&[("cache-control", "max-age=3600")]),
                )
                .with_headers(
                    "http://x/stale",
                    200,
                    b"one".to_vec(),
                    headers(&[("cache-control", "no-cache"), ("etag", "\"v1\"")]),
                ),
        );
        let (mut cache, shared) = http_cache(&client);
        let (fresh, stale) = (url("http://x/fresh"), url("http://x/stale"));

        cache.state(1, &fresh, &shared);
        settle(&mut cache, &fresh);
        cache.state(2, &fresh, &shared);
        cache.release(1);
        cache.state(1, &fresh, &shared);
        settle(&mut cache, &fresh);
        assert_eq!(client.requests(), ["http://x/fresh"], "fresh: loaded once");

        cache.state(1, &stale, &shared);
        settle(&mut cache, &stale);
        // the same document asking again isn't a new use
        cache.state(1, &stale, &shared);
        // another document: asked about, the old one served meanwhile
        let now = cache.state(2, &stale, &shared);
        assert_eq!(now.ready().unwrap().bytes, b"one");
        let repaint = settle(&mut cache, &stale);
        assert!(repaint.is_empty(), "unchanged: nothing repaints");
        assert_eq!(
            client.requests_if_none_match()[1..],
            [
                ("http://x/stale".to_string(), None),
                ("http://x/stale".to_string(), Some("\"v1\"".to_string())),
            ]
        );
        let bytes = cache.stats().1;

        // changed on the server: the next document's use replaces it
        client.set(
            "http://x/stale",
            200,
            b"three".to_vec(),
            headers(&[("cache-control", "no-cache"), ("etag", "\"v2\"")]),
        );
        cache.state(3, &stale, &shared);
        let mut repaint = settle(&mut cache, &stale);
        repaint.sort_unstable();
        assert_eq!(repaint, [1, 2, 3]);
        assert_eq!(
            cache.state(3, &stale, &shared).ready().unwrap().bytes,
            b"three"
        );
        assert_eq!(cache.stats().1, bytes + 2, "its bytes counted anew");
    }

    /// A `no-store` response goes once nothing uses it; a kept one stays
    /// (ADR-0227).
    #[test]
    fn a_no_store_response_goes_when_unused() {
        use rwg_resources::testing::MockHttpClient;
        let client = Arc::new(
            MockHttpClient::new()
                .with_headers(
                    "http://x/secret",
                    200,
                    b"s".to_vec(),
                    headers(&[("cache-control", "no-store")]),
                )
                .with("http://x/plain", 200, b"p".to_vec()),
        );
        let (mut cache, shared) = http_cache(&client);
        let (secret, plain) = (url("http://x/secret"), url("http://x/plain"));
        cache.state(1, &secret, &shared);
        cache.state(1, &plain, &shared);
        settle(&mut cache, &secret);
        settle(&mut cache, &plain);
        assert_eq!(cache.stats().0, 2);
        cache.release(1);
        assert_eq!(cache.stats(), (1, 1), "only the kept one");
    }
}
