//! `rwg-logview` - a virtualized, monospace log viewer component for rwg
//! (`../../docs/adrs/ADR-0063.md`).
//!
//! The view never holds the file. It shows *virtual lines* that an external
//! [`TextDocument`] produces on its own thread - the document reads, splits
//! long lines for word wrap, and styles text runs; the view asks for the
//! lines it is about to show and draws them. That keeps it usable on files
//! of any size (a terabyte log whose line count isn't known yet included).
//!
//! ```ignore
//! // after `load_html` (e.g. in a window's `on_ready`)
//! let views = rwg_logview::install(doc);
//! let node = doc.query("#log").unwrap();
//! let handle = views.bind(doc, node, my_document);
//! handle.on_action(|doc, action| println!("clicked {}", action.action));
//! ```
//!
//! Markup: `<log-view id=log tabindex=0></log-view>` (or any element with
//! `behavior: log-view`). Styling is plain CSS on the element plus two
//! virtual elements (ADR-0062):
//!
//! ```css
//! log-view            { font-size: 13px; color: #ddd; background-color: #1e1e1e; }
//! log-view gutter     { color: #777; background-color: #252525; border-right: 1px solid #333; }
//! log-view run.error  { color: #f66; font-weight: bold; }
//! log-view run.link   { color: #6af; text-decoration: underline; cursor: pointer; }
//! ```
//!
//! Features: line-number gutter (`-` while a line's index isn't known),
//! word wrap (the document splits lines; the view tells it the width in
//! characters on resize), horizontal scrolling with wrap off, wheel /
//! keyboard / scrollbar navigation, `tail -f` following, per-run hover tips
//! and click actions; text selection and copy (ADR-0082) - the selection is
//! two bookmarks ([`LogPosition`]), never the text, so selecting a whole
//! 10 GB log costs nothing until something is copied. Not yet: search.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use rwg_dom::NodeId;
use rwg_engine::{Document, DocumentRemote};

mod document;
pub mod memory;
mod view;

pub use document::{
    Direction, DocLine, DocumentInfo, DocumentSink, LineAnchor, LinePart, LinesReply, LinesRequest,
    TextDocument, TextRun,
};

/// A place between two characters: `byte` bytes into the physical line that
/// starts at document offset `line_offset` (its parts concatenated -
/// [`DocLine`]). Ordered by document position. A selection's ends are
/// these: bookmarks, valid however far the view scrolls (ADR-0082).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LogPosition {
    /// the line's [`DocLine::offset`]
    pub line_offset: u64,
    /// into the line's text, on a character boundary
    pub byte: u32,
}

impl LogPosition {
    /// The start of the document.
    pub const START: LogPosition = LogPosition {
        line_offset: 0,
        byte: 0,
    };
    /// The end of the document, wherever it is when the position is used.
    pub const END: LogPosition = LogPosition {
        line_offset: u64::MAX,
        byte: u32::MAX,
    };

    pub fn new(line_offset: u64, byte: u32) -> Self {
        LogPosition { line_offset, byte }
    }
}

/// A selected range: from `start` up to, not including, `end`
/// (`start <= end`). What a copy handler gets ([`LogViewHandle::on_copy`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogSelection {
    pub start: LogPosition,
    pub end: LogPosition,
}

impl LogSelection {
    /// The range between two positions, in either order.
    pub fn new(a: LogPosition, b: LogPosition) -> Self {
        LogSelection {
            start: a.min(b),
            end: a.max(b),
        }
    }

    /// The whole document.
    pub fn all() -> Self {
        LogSelection {
            start: LogPosition::START,
            end: LogPosition::END,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
}

/// What a copy gathers by default before giving up (16 MiB of text); see
/// [`LogViewHandle::set_copy_limit`].
pub const DEFAULT_COPY_LIMIT: usize = 16 * 1024 * 1024;

/// The `behavior:` name [`install`] registers.
pub const BEHAVIOR: &str = "log-view";

/// Defaults for the `<log-view>` tag. `:where()` keeps them at zero
/// specificity, so any author rule for `log-view` wins regardless of order.
const DEFAULT_CSS: &str = ":where(log-view) { display: block; behavior: log-view; \
     overflow: hidden; font-family: ui-monospace, \"Cascadia Mono\", Consolas, monospace; \
     white-space: pre; scrollbar-width: 10px; } \
     :where(log-view)::selection { background-color: rgba(0, 120, 215, 0.35); }";

/// A clicked run that carries an action ([`TextRun::action`]).
#[derive(Clone, Debug, PartialEq)]
pub struct LineAction {
    /// the physical line's byte offset and (if known) index
    pub line_offset: u64,
    pub line_index: Option<u64>,
    /// which wrapped part of the line, and the clicked column within it
    pub part: usize,
    pub column: usize,
    /// the run's payload
    pub action: Arc<str>,
}

type ActionCallback = Box<dyn FnMut(&mut Document, &LineAction)>;
type FollowCallback = Box<dyn FnMut(&mut Document, bool)>;
type CopyCallback = Box<dyn FnMut(&mut Document, &LogSelection)>;

/// A change requested through a [`LogViewHandle`], applied by the view on
/// its next frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Command {
    SetWrap(bool),
    SetLineNumbers(bool),
    SetFollow(bool),
    ScrollTo(LineAnchor),
    Reset,
    Select(Option<LogSelection>),
    Copy,
}

/// State shared by a bound view and its handle (UI thread only).
pub(crate) struct Shared {
    pub(crate) document: Box<dyn TextDocument>,
    pub(crate) inbox: Arc<Mutex<document::Inbox>>,
    pub(crate) commands: Vec<Command>,
    pub(crate) on_action: Option<ActionCallback>,
    pub(crate) on_follow_changed: Option<FollowCallback>,
    pub(crate) on_copy: Option<CopyCallback>,
    pub(crate) on_copy_too_large: Option<CopyCallback>,
    pub(crate) copy_limit: usize,
    /// mirrored by the view every frame, for the handle's getters
    pub(crate) following: bool,
    pub(crate) wrap: bool,
    pub(crate) line_numbers: bool,
    pub(crate) selection: Option<LogSelection>,
}

type Registry = Rc<RefCell<HashMap<NodeId, Rc<RefCell<Shared>>>>>;

/// The log-view component installed into one [`Document`]; binds documents
/// to elements. Cheap to clone.
#[derive(Clone, Default)]
pub struct LogViews {
    registry: Registry,
}

/// Register the `log-view` behavior and its default styles in `doc`.
/// Call it **after** `load_html` (loading a page replaces the author
/// stylesheets this adds), e.g. from rwg-win's
/// a window's `on_ready` (`rwg::Window::builder`).
pub fn install(doc: &mut Document) -> LogViews {
    let views = LogViews::default();
    let registry = Rc::clone(&views.registry);
    doc.register_behavior(BEHAVIOR, move |node| {
        view::LogView::new(node, Rc::clone(&registry))
    });
    doc.add_author_css(DEFAULT_CSS);
    views
}

impl LogViews {
    /// Show `document` in the log-view element `node`. Calls
    /// [`TextDocument::attach`] right away; the view starts requesting lines
    /// on its next frame. Binding again replaces the previous document.
    pub fn bind(
        &self,
        doc: &mut Document,
        node: NodeId,
        document: impl TextDocument,
    ) -> LogViewHandle {
        let inbox = Arc::new(Mutex::new(document::Inbox::default()));
        let remote = doc.remote();
        let mut document: Box<dyn TextDocument> = Box::new(document);
        document.attach(DocumentSink::new(Arc::clone(&inbox), remote.clone(), node));
        let shared = Rc::new(RefCell::new(Shared {
            document,
            inbox,
            commands: Vec::new(),
            on_action: None,
            on_follow_changed: None,
            on_copy: None,
            on_copy_too_large: None,
            copy_limit: DEFAULT_COPY_LIMIT,
            following: false,
            wrap: false,
            line_numbers: true,
            selection: None,
        }));
        self.registry.borrow_mut().insert(node, Rc::clone(&shared));
        doc.request_paint(node);
        LogViewHandle {
            shared,
            node,
            remote,
        }
    }
}

/// Controls one bound log view (UI thread only). Cheap to clone. Setters
/// take effect on the view's next frame.
#[derive(Clone)]
pub struct LogViewHandle {
    shared: Rc<RefCell<Shared>>,
    node: NodeId,
    remote: DocumentRemote,
}

impl LogViewHandle {
    /// The element this view draws into.
    pub fn node(&self) -> NodeId {
        self.node
    }

    /// Word wrap on/off (off by default). The view tells the document the
    /// new width ([`TextDocument::set_wrap`]) and reloads around the line at
    /// the top.
    pub fn set_wrap(&self, wrap: bool) {
        self.command(Command::SetWrap(wrap));
    }

    pub fn wrap(&self) -> bool {
        self.shared.borrow().wrap
    }

    /// Show the line-number gutter (on by default).
    pub fn set_line_numbers(&self, on: bool) {
        self.command(Command::SetLineNumbers(on));
    }

    pub fn line_numbers(&self) -> bool {
        self.shared.borrow().line_numbers
    }

    /// Follow the end of the document (`tail -f`): jump to the end and stay
    /// there as it grows. Scrolling up turns it off; reaching the end again
    /// (End, Ctrl+End, the scrollbar's bottom) turns it back on.
    pub fn set_follow(&self, follow: bool) {
        self.command(Command::SetFollow(follow));
    }

    pub fn is_following(&self) -> bool {
        self.shared.borrow().following
    }

    /// Scroll so the line at `anchor` is at the top.
    pub fn scroll_to(&self, anchor: LineAnchor) {
        self.command(Command::ScrollTo(anchor));
    }

    /// Drop everything cached and ask the document again.
    pub fn reset(&self) {
        self.command(Command::Reset);
    }

    /// Called (after the click's event dispatch) when a run with an
    /// [`TextRun::action`] is clicked. Replaces any previous callback.
    /// Called (after the event's dispatch) when the *user* starts or stops
    /// following the end - End / Ctrl+End, scrolling onto the end or away
    /// from it, dragging the scrollbar to the bottom. Not called for
    /// [`set_follow`](Self::set_follow), whose caller already knows. Lets a
    /// toolbar keep a "Follow" toggle in sync. Replaces any previous
    /// callback.
    pub fn on_follow_changed(&self, f: impl FnMut(&mut Document, bool) + 'static) {
        self.shared.borrow_mut().on_follow_changed = Some(Box::new(f));
    }

    pub fn on_action(&self, f: impl FnMut(&mut Document, &LineAction) + 'static) {
        self.shared.borrow_mut().on_action = Some(Box::new(f));
    }

    /// The current selection, if any (mirrored by the view after each event
    /// and frame).
    pub fn selection(&self) -> Option<LogSelection> {
        self.shared.borrow().selection
    }

    /// Select a range (`None` clears), e.g. a search hit.
    pub fn set_selection(&self, selection: Option<LogSelection>) {
        self.command(Command::Select(selection));
    }

    /// Select the whole document - as Ctrl+A does.
    pub fn select_all(&self) {
        self.set_selection(Some(LogSelection::all()));
    }

    /// Copy the selection - as Ctrl+C does: the [`on_copy`](Self::on_copy)
    /// handler if one is set, else the view gathers the text itself - from
    /// its cache, or by asking the document for the lines it doesn't hold -
    /// and puts it on the document's clipboard once it's all there, unless
    /// it exceeds the [copy limit](Self::set_copy_limit).
    pub fn copy(&self) {
        self.command(Command::Copy);
    }

    /// Handle copies yourself: `f` gets the selection's two bookmarks and
    /// the view gathers nothing - e.g. to stream a 10 GB range to a file.
    /// Replaces any previous handler.
    pub fn on_copy(&self, f: impl FnMut(&mut Document, &LogSelection) + 'static) {
        self.shared.borrow_mut().on_copy = Some(Box::new(f));
    }

    /// Called instead when a default copy would exceed the copy limit; the
    /// clipboard is left alone. Without it, the view reports a
    /// `logview.copy` diagnostic. Replaces any previous handler.
    pub fn on_copy_too_large(&self, f: impl FnMut(&mut Document, &LogSelection) + 'static) {
        self.shared.borrow_mut().on_copy_too_large = Some(Box::new(f));
    }

    /// The most text, in bytes, a default copy gathers
    /// ([`DEFAULT_COPY_LIMIT`] unless set).
    pub fn set_copy_limit(&self, bytes: usize) {
        self.shared.borrow_mut().copy_limit = bytes;
    }

    pub fn copy_limit(&self) -> usize {
        self.shared.borrow().copy_limit
    }

    fn command(&self, c: Command) {
        self.shared.borrow_mut().commands.push(c);
        let node = self.node;
        self.remote.post(move |doc| doc.request_paint(node));
    }
}
