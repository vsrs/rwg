//! [`MemoryDocument`] - a reference [`TextDocument`]: text in memory, but
//! served exactly the way a disk-backed document must be (ADR-0063): every
//! request is answered from the document's own worker thread, optionally
//! after a simulated I/O latency, and the line index can be held back
//! ("still counting") for a while. Tests, examples and prototypes use it; a
//! real file viewer implements [`TextDocument`] over its own reader.
//!
//! Lines are split on `\n` (a trailing `\r` is dropped). Styling comes from
//! a [`Decorator`] run per physical line on the worker thread; its runs are
//! in the *whole line's* byte offsets and are split across wrapped parts
//! here.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::document::{
    Direction, DocLine, DocumentInfo, DocumentSink, LineAnchor, LinePart, LinesReply, LinesRequest,
    TextDocument, TextRun,
};

/// A styled span over a whole physical line, byte offsets into that line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineRun {
    pub range: Range<usize>,
    pub style: Option<Arc<str>>,
    pub tip: Option<Arc<str>>,
    pub action: Option<Arc<str>>,
}

/// Styles one physical line (runs sorted, non-overlapping). Runs on the
/// document's worker thread.
pub type Decorator = Arc<dyn Fn(&str) -> Vec<LineRun> + Send + Sync>;

/// Tuning for a [`MemoryDocument`].
#[derive(Clone, Debug)]
pub struct MemoryOptions {
    /// sleep before answering each request - simulates disk latency
    pub latency: Duration,
    /// report no line count / indices until this long after creation -
    /// simulates a line index still being built for a huge file
    pub index_delay: Option<Duration>,
    /// with wrap off, lines longer than this many characters are still split
    /// into parts (a document's own limit, so no single row is unbounded)
    pub max_line_chars: u32,
}

impl Default for MemoryOptions {
    fn default() -> Self {
        MemoryOptions {
            latency: Duration::ZERO,
            index_delay: None,
            max_line_chars: 4096,
        }
    }
}

struct Store {
    text: String,
    /// byte offset of every line start
    starts: Vec<usize>,
    longest: u64,
}

impl Store {
    fn line_range(&self, k: usize) -> Range<usize> {
        let start = self.starts[k];
        let mut end = self.starts.get(k + 1).map_or(self.text.len(), |&n| n - 1);
        if self.text.as_bytes().get(end.wrapping_sub(1)) == Some(&b'\r') && end > start {
            end -= 1;
        }
        // the last line may carry a trailing '\n' with nothing after it
        if k + 1 == self.starts.len() && self.text[start..end].ends_with('\n') {
            end -= 1;
        }
        start..end
    }

    fn append(&mut self, s: &str) {
        let old = self.text.len();
        if s.is_empty() {
            return;
        }
        if old == 0 || self.text.ends_with('\n') {
            self.starts.push(old);
        }
        self.text.push_str(s);
        let new = self.text.len();
        for (i, b) in s.bytes().enumerate() {
            if b == b'\n' && old + i + 1 < new {
                self.starts.push(old + i + 1);
            }
        }
        // longest line: re-measure the lines this append touched
        let first = self.starts.partition_point(|&p| p <= old).saturating_sub(1);
        for k in first..self.starts.len() {
            let r = self.line_range(k);
            let chars = self.text[r].chars().count() as u64;
            self.longest = self.longest.max(chars);
        }
    }
}

enum Msg {
    Attach(DocumentSink),
    Wrap(Option<u32>),
    Request(LinesRequest),
    Cancel(u64),
    Changed,
    Shutdown,
}

/// See the [module docs](self).
pub struct MemoryDocument {
    tx: Sender<Msg>,
}

/// Appends to a [`MemoryDocument`] from any thread (a `tail -f` source).
#[derive(Clone)]
pub struct MemoryWriter {
    store: Arc<RwLock<Store>>,
    tx: Sender<Msg>,
}

impl MemoryWriter {
    /// Append text; `\n` ends lines. The view is told the document grew.
    pub fn append(&self, text: &str) {
        self.store
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .append(text);
        let _ = self.tx.send(Msg::Changed);
    }
}

impl MemoryDocument {
    /// An empty document plus its writer. `decorate` styles each line.
    pub fn new(
        decorate: impl Fn(&str) -> Vec<LineRun> + Send + Sync + 'static,
        options: MemoryOptions,
    ) -> (MemoryDocument, MemoryWriter) {
        let decorate: Decorator = Arc::new(decorate);
        let store = Arc::new(RwLock::new(Store {
            text: String::new(),
            starts: Vec::new(),
            longest: 0,
        }));
        let (tx, rx) = mpsc::channel();
        let worker_store = Arc::clone(&store);
        std::thread::Builder::new()
            .name("rwg-logview-memory".into())
            .spawn(move || worker(rx, worker_store, decorate, options))
            .expect("spawn the document thread");
        (
            MemoryDocument { tx: tx.clone() },
            MemoryWriter { store, tx },
        )
    }

    /// A document with plain, unstyled lines.
    pub fn plain(options: MemoryOptions) -> (MemoryDocument, MemoryWriter) {
        Self::new(|_: &str| Vec::new(), options)
    }
}

impl Drop for MemoryDocument {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
    }
}

impl TextDocument for MemoryDocument {
    fn attach(&mut self, sink: DocumentSink) {
        let _ = self.tx.send(Msg::Attach(sink));
    }
    fn set_wrap(&mut self, columns: Option<u32>) {
        let _ = self.tx.send(Msg::Wrap(columns));
    }
    fn request(&mut self, request: LinesRequest) {
        let _ = self.tx.send(Msg::Request(request));
    }
    fn cancel(&mut self, id: u64) {
        let _ = self.tx.send(Msg::Cancel(id));
    }
}

struct Worker {
    store: Arc<RwLock<Store>>,
    decorate: Decorator,
    options: MemoryOptions,
    sink: Option<DocumentSink>,
    wrap: Option<u32>,
    index_ready: bool,
}

fn worker(
    rx: Receiver<Msg>,
    store: Arc<RwLock<Store>>,
    decorate: Decorator,
    options: MemoryOptions,
) {
    let index_at = options.index_delay.map(|d| Instant::now() + d);
    let mut w = Worker {
        store,
        decorate,
        index_ready: index_at.is_none(),
        options,
        sink: None,
        wrap: None,
    };
    let mut queue: Vec<Msg> = Vec::new();
    let mut cancelled: HashSet<u64> = HashSet::new();
    loop {
        // wait for work (or the index "finishing")
        let msg = match index_at.filter(|_| !w.index_ready) {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(m) => Some(m),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(m) => Some(m),
                Err(_) => return,
            },
        };
        if msg.is_none() {
            w.index_ready = true;
            w.send_info();
            continue;
        }
        queue.extend(msg);
        // take everything already queued, so cancels can drop stale requests
        queue.extend(rx.try_iter());
        for m in &queue {
            if let Msg::Cancel(id) = m {
                cancelled.insert(*id);
            }
        }
        for m in queue.drain(..) {
            match m {
                Msg::Attach(sink) => {
                    w.sink = Some(sink);
                    w.send_info();
                }
                Msg::Wrap(cols) => w.wrap = cols,
                Msg::Request(r) => {
                    if cancelled.remove(&r.id) {
                        continue;
                    }
                    if !w.options.latency.is_zero() {
                        std::thread::sleep(w.options.latency);
                    }
                    let reply = w.answer(r);
                    if let Some(s) = &w.sink {
                        s.lines(reply);
                    }
                }
                Msg::Cancel(_) => {}
                Msg::Changed => w.send_info(),
                Msg::Shutdown => return,
            }
        }
        if w.sink.as_ref().is_some_and(|s| !s.is_alive()) {
            return; // the window is gone
        }
    }
}

impl Worker {
    fn send_info(&self) {
        let Some(sink) = &self.sink else { return };
        let st = self.store.read().unwrap_or_else(|e| e.into_inner());
        sink.info(DocumentInfo {
            size: st.text.len() as u64,
            line_count: self.index_ready.then_some(st.starts.len() as u64),
            longest_line: st.longest,
        });
    }

    fn answer(&self, r: LinesRequest) -> LinesReply {
        let st = self.store.read().unwrap_or_else(|e| e.into_inner());
        let n = st.starts.len();
        // `k` = the first line at/after the anchor
        let k = match r.anchor {
            LineAnchor::Offset(x) => st.starts.partition_point(|&s| (s as u64) < x),
            LineAnchor::Index(i) if self.index_ready => (i as usize).min(n),
            LineAnchor::Index(_) => 0,
            LineAnchor::End => n,
        };
        let range = match r.direction {
            Direction::Forward => k..(k + r.count).min(n),
            Direction::Backward => k.saturating_sub(r.count)..k,
        };
        let lines = range.clone().map(|i| self.line(&st, i)).collect();
        LinesReply {
            id: r.id,
            lines,
            reached_start: range.start == 0,
            reached_end: range.end >= n,
        }
    }

    fn line(&self, st: &Store, k: usize) -> DocLine {
        let r = st.line_range(k);
        let text = &st.text[r.clone()];
        let runs = (self.decorate)(text);
        let limit = self.wrap.unwrap_or(self.options.max_line_chars).max(1) as usize;
        DocLine {
            offset: r.start as u64,
            index: self.index_ready.then_some(k as u64),
            parts: split_parts(text, &runs, limit),
        }
    }
}

/// Cut `text` into parts of at most `limit` characters, carrying `runs`
/// (whole-line byte offsets) into each part's own offsets.
pub fn split_parts(text: &str, runs: &[LineRun], limit: usize) -> Vec<LinePart> {
    // a short line has two bounds, its start and end: inline, no
    // allocation (SV-31, ADR-0154)
    let mut bounds: smallvec::SmallVec<[usize; 4]> = smallvec::smallvec![0usize];
    // character starts found from the bytes: every byte that isn't a UTF-8
    // continuation (`10xxxxxx`) starts one scalar. `char_indices` would
    // decode each `char` only to drop it, and whether that decoding inlines
    // is up to the optimizer - at `opt-level = "z"` + LTO it once stopped
    // inlining, two calls per character (ADR-0082)
    let mut n = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if b & 0xc0 == 0x80 {
            continue;
        }
        if n > 0 && n.is_multiple_of(limit) {
            bounds.push(i);
        }
        n += 1;
    }
    bounds.push(text.len());
    bounds.dedup();
    if bounds.len() == 1 {
        bounds.push(0); // an empty line is one empty part
    }
    bounds
        .windows(2)
        .map(|w| {
            let (ps, pe) = (w[0], w[1]);
            let runs = runs
                .iter()
                .filter_map(|r| {
                    let s = r.range.start.max(ps);
                    let e = r.range.end.min(pe);
                    (s < e).then(|| TextRun {
                        range: (s - ps) as u32..(e - ps) as u32,
                        style: r.style.clone(),
                        tip: r.tip.clone(),
                        action: r.action.clone(),
                    })
                })
                .collect();
            LinePart {
                text: text[ps..pe].to_string(),
                runs,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(r: Range<usize>, style: &str) -> LineRun {
        LineRun {
            range: r,
            style: Some(style.into()),
            ..LineRun::default()
        }
    }

    #[test]
    fn split_carries_a_run_across_a_part_boundary() {
        let parts = split_parts("abcdefgh", &[run(2..6, "x")], 4);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].text, "abcd");
        assert_eq!(parts[1].text, "efgh");
        assert_eq!(parts[0].runs[0].range, 2..4);
        assert_eq!(parts[1].runs[0].range, 0..2);
        assert_eq!(parts[1].runs[0].style.as_deref(), Some("x"));
    }

    #[test]
    fn split_counts_characters_not_bytes() {
        let parts = split_parts("Здравствуйте", &[], 4);
        let texts: Vec<&str> = parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["Здра", "вств", "уйте"]);
    }

    #[test]
    fn split_handles_every_utf8_width_and_cuts_runs_at_part_bounds() {
        // 1-, 2-, 3- and 4-byte characters, two per part
        let run = LineRun {
            range: 1..10,
            style: Some("x".into()),
            ..Default::default()
        };
        let parts = split_parts("aЖ€😀z", &[run], 2);
        let texts: Vec<&str> = parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["aЖ", "€😀", "z"]);
        assert_eq!(parts[0].runs[0].range, 1..3);
        assert_eq!(parts[1].runs[0].range, 0..7);
        assert!(parts[2].runs.is_empty());
    }

    #[test]
    fn an_empty_line_is_one_empty_part() {
        let parts = split_parts("", &[], 10);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].text, "");
    }

    #[test]
    fn store_line_ranges_drop_terminators() {
        let mut st = Store {
            text: String::new(),
            starts: Vec::new(),
            longest: 0,
        };
        st.append("one\r\ntwo\nthr");
        st.append("ee\n");
        let lines: Vec<&str> = (0..st.starts.len())
            .map(|k| &st.text[st.line_range(k)])
            .collect();
        assert_eq!(
            lines,
            ["one", "two", "three"],
            "an append continues the open last line"
        );
        assert_eq!(st.longest, 5);
        st.append("\n");
        assert_eq!(st.starts.len(), 4, "an empty line after a newline");
        assert_eq!(&st.text[st.line_range(3)], "");
    }
}
