//! The contract between the log view and the external text document that
//! feeds it (ADR-0063).
//!
//! The document owns all I/O and does it on its own thread(s): every
//! [`TextDocument`] method is called on the UI thread and must return
//! immediately. Answers travel back through a [`DocumentSink`] - a `Send`
//! handle the view gives the document once, on [`TextDocument::attach`].
//!
//! How lines are addressed: see [`TextDocument`].

use std::ops::Range;
use std::sync::{Arc, Mutex};

use rwg_dom::NodeId;
use rwg_engine::DocumentRemote;

/// Where a request starts. See [`TextDocument`] for how lines are addressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAnchor {
    /// a byte position; the first line starting at or after it
    Offset(u64),
    /// a physical line index - only meaningful once the document knows
    /// indices ([`DocumentInfo::line_count`] is `Some`)
    Index(u64),
    /// the end of the document
    End,
}

/// Which way a request reads from its anchor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

/// A request for physical lines, from the view to the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinesRequest {
    /// echoed back in [`LinesReply::id`]; the view ignores replies to
    /// requests it no longer waits for
    pub id: u64,
    pub anchor: LineAnchor,
    pub direction: Direction,
    /// how many physical lines (each with all its parts); the document may
    /// return fewer near either end
    pub count: usize,
}

/// One styled span of a [`LinePart`]'s text. The font never changes; a
/// run only names a style, a hover tip and a click action.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextRun {
    /// byte range in the part's text (on character boundaries)
    pub range: Range<u32>,
    /// CSS class of the virtual `run` element styling it - `"error"` is
    /// styled by `log-view run.error { ... }` (ADR-0062); `None` = the view's
    /// plain text style
    pub style: Option<Arc<str>>,
    /// hover tip text (ADR-0060)
    pub tip: Option<Arc<str>>,
    /// opaque payload handed to the view's action callback when the run is
    /// clicked
    pub action: Option<Arc<str>>,
}

/// One virtual line: a physical line, or one wrapped/split piece of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinePart {
    pub text: String,
    /// sorted, non-overlapping; text outside every run uses the plain style
    pub runs: Vec<TextRun>,
}

/// A physical line, with all of its parts.
#[derive(Clone, Debug, PartialEq)]
pub struct DocLine {
    /// byte offset of the line's first byte
    pub offset: u64,
    /// 0-based line index, once the document knows it
    pub index: Option<u64>,
    /// never empty - an empty line is one empty part. Concatenated, the
    /// parts are the line's text: selection positions ([`crate::LogPosition`])
    /// count bytes into it, and a copy joins lines with `\n`.
    pub parts: Vec<LinePart>,
}

/// The document's answer to a [`LinesRequest`].
#[derive(Clone, Debug, PartialEq)]
pub struct LinesReply {
    pub id: u64,
    /// ascending; may be empty
    pub lines: Vec<DocLine>,
    /// the first returned line is the document's first line (or there are
    /// no lines before the anchor at all)
    pub reached_start: bool,
    /// the last returned line is the document's last line (or there are no
    /// lines after the anchor at all)
    pub reached_end: bool,
}

/// What the document knows about itself; sent whenever it changes (the file
/// grew, the line index finished, ...).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocumentInfo {
    /// total size in bytes
    pub size: u64,
    /// number of physical lines, once the line index is complete - `None`
    /// while it's still being counted (the view then positions its scrollbar
    /// by byte offset and shows `-` for unknown line numbers)
    pub line_count: Option<u64>,
    /// the longest physical line seen so far, in characters - the horizontal
    /// scroll range with wrap off
    pub longest_line: u64,
}

/// The external text document a log view shows (ADR-0063). Every method is
/// called on the UI thread and **must not block**: do the work on the
/// document's own thread and answer through the [`DocumentSink`].
///
/// # Lines, parts, addressing
///
/// A *physical line* is one line of the file, without its line terminator
/// (documents never hand out line ends). It is identified by the **byte
/// offset of its first byte** - always known, even in a terabyte file whose
/// line index is still being built - plus its 0-based **index** once the
/// document knows it. With word wrap on, the document splits a physical line
/// into one or more **parts** (virtual lines) of at most the wrap width in
/// characters; with it off, the document may still split a line longer than
/// its own limit. A part never ends mid-character.
///
/// Requests name a [`LineAnchor`] and a [`Direction`]:
///
/// | anchor | `Forward` returns | `Backward` returns |
/// |---|---|---|
/// | `Offset(x)` | lines whose start is `>= x` | lines whose start is `< x` |
/// | `Index(i)` | lines `i, i+1, ...` | lines `..., i-2, i-1` |
/// | `End` | nothing (`reached_end`) | the last lines of the document |
///
/// Any byte position is a valid `Offset` - the document finds the first line
/// starting at or after it. Lines are always returned in ascending order,
/// each with **all** of its parts.
pub trait TextDocument: 'static {
    /// Called once, when the document is bound to a view. Keep the sink;
    /// send an initial [`DocumentSink::info`] as soon as the size is known.
    fn attach(&mut self, sink: DocumentSink);

    /// The wrap width in characters (`None` = no word wrap). Called when the
    /// view is resized or wrap is toggled, before the requests that depend
    /// on it; it applies to every request after it.
    fn set_wrap(&mut self, columns: Option<u32>);

    /// Ask for lines. Answer with exactly one [`DocumentSink::lines`]
    /// carrying the same id (an empty reply is fine).
    fn request(&mut self, request: LinesRequest);

    /// The view no longer waits for request `id` (it scrolled elsewhere).
    /// Optional: a stale reply is ignored anyway.
    fn cancel(&mut self, id: u64) {
        let _ = id;
    }

    /// The view is following the end of the document (`tail -f`). A
    /// document that watches its file may use this to poll faster.
    fn set_follow(&mut self, follow: bool) {
        let _ = follow;
    }
}

/// Everything the document has sent since the view last looked.
#[derive(Default)]
pub(crate) struct Inbox {
    pub(crate) replies: Vec<LinesReply>,
    pub(crate) info: Option<DocumentInfo>,
    /// the document's content changed wholesale (rotated, truncated, ...)
    pub(crate) reset: bool,
    /// a wake-up is already queued for the UI thread
    notified: bool,
}

impl Inbox {
    /// Take everything, re-arming the wake-up.
    pub(crate) fn take(&mut self) -> Inbox {
        let mut out = std::mem::take(self);
        out.notified = false;
        out
    }
}

/// The document's way back to its view - `Send + Sync + Clone`, usable from
/// any thread. Each call stores the message and, unless a wake-up is already
/// pending, asks the UI thread to repaint the view (ADR-0061), which picks
/// up everything stored so far in that same frame.
#[derive(Clone)]
pub struct DocumentSink {
    inbox: Arc<Mutex<Inbox>>,
    remote: DocumentRemote,
    node: NodeId,
}

impl DocumentSink {
    pub(crate) fn new(inbox: Arc<Mutex<Inbox>>, remote: DocumentRemote, node: NodeId) -> Self {
        DocumentSink {
            inbox,
            remote,
            node,
        }
    }

    /// Deliver the answer to a [`LinesRequest`].
    pub fn lines(&self, reply: LinesReply) {
        self.push(|i| i.replies.push(reply));
    }

    /// The document's size / line count / longest line changed.
    pub fn info(&self, info: DocumentInfo) {
        self.push(|i| i.info = Some(info));
    }

    /// Everything the view has cached is stale (the file was replaced,
    /// truncated or rotated): it drops its cache and asks again.
    pub fn reset(&self) {
        self.push(|i| i.reset = true);
    }

    /// `false` once the view's document (the window) is gone - a reader
    /// thread can stop.
    pub fn is_alive(&self) -> bool {
        self.remote.is_alive()
    }

    fn push(&self, f: impl FnOnce(&mut Inbox)) {
        let wake = {
            let mut inbox = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut inbox);
            !std::mem::replace(&mut inbox.notified, true)
        };
        if wake {
            let node = self.node;
            self.remote.post(move |doc| doc.request_paint(node));
        }
    }
}

impl std::fmt::Debug for DocumentSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocumentSink")
            .field("node", &self.node)
            .finish_non_exhaustive()
    }
}
