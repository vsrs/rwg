//! The `log-view` behavior: viewport over a window of cached lines fetched
//! asynchronously from a [`TextDocument`] (ADR-0063).
//!
//! **Model.** The view caches a *contiguous* run of physical lines
//! (`cache`, ascending by byte offset) around the visible area and knows
//! whether that run touches the document's start / end. The top of the
//! viewport is a line offset plus a wrapped-part index. Navigation inside
//! the cache is synchronous; reaching its edge asks the document for more
//! (at most one forward, one backward and one "jump" request in flight;
//! replies to anything else are dropped by id). A jump (scrollbar drag,
//! Home/End, `scroll_to`, a wrap-width change) replaces the cache.
//!
//! **Frame.** `on_frame` drains what the document sent, applies handle
//! commands, keeps the cache filled, then lays out the visible rows -
//! shaping each visible part's styled segments once (cached per line) on a
//! fixed monospace grid - and records the geometry `paint`, `tooltip_at`,
//! `cursor_at` and pointer events replay.
//!
//! **Selection** (ADR-0082) is two [`LogPosition`]s - anchor and focus - so
//! it survives scrolling and trimming. A copy gathers the text from the
//! cache when it holds the whole range, else asks the document for the
//! lines in chunks (`CopyJob`, alongside the view's own requests) up to the
//! copy limit; a host `on_copy` handler replaces all of that.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use rwg_css::ComputedStyle;
use rwg_dom::NodeId;
use rwg_engine::behavior::{BehaviorFrameCtx, BehaviorPaintCtx};
use rwg_engine::events::{Event, EventKind, EventType};
use rwg_engine::{Behavior, BehaviorCtx, CursorIcon, Document, Key, NamedKey, TooltipHit};
use rwg_geom::{Point, Rect};
use rwg_gfx::{Corners, GlyphRun};
use rwg_value::Color;

use crate::document::{
    Direction, DocLine, DocumentInfo, LineAnchor, LinePart, LinesReply, LinesRequest,
};
use crate::{Command, LineAction, LogPosition, LogSelection, Registry, Shared};

/// Lines asked for per request, in screens' worth of rows.
const FETCH_SCREENS: usize = 2;
/// Cached lines kept beyond the visible area, per side, in screens.
const KEEP_SCREENS: usize = 4;
/// Lines per request while gathering a copy.
const COPY_CHUNK: usize = 4096;
/// Smallest scrollbar thumb, px.
const MIN_THUMB: f32 = 18.0;
/// Gutter digits never fewer than this, so it doesn't jitter as numbers grow.
const MIN_DIGITS: usize = 5;
/// Shown in the gutter for a line whose index isn't known yet.
const UNKNOWN_NUMBER: &str = "\u{2014}";

/// One styled, shaped piece of a part, on the monospace grid.
struct Segment {
    /// first column and width in columns (characters)
    col: u32,
    cols: u32,
    /// index into the part's runs, for tips / actions
    run: Option<usize>,
    style: Rc<ComputedStyle>,
    /// pre-shaped glyphs; empty with a measurer that doesn't shape (tests),
    /// then its text is drawn as a plain text run
    glyphs: Vec<GlyphRun>,
    /// its bytes in the part's text, which the cached line keeps: no copy
    /// per segment (ST-54, ADR-0155)
    range: std::ops::Range<u32>,
}

/// Shaped text for a gutter cell.
struct NumberCell {
    width: f32,
    glyphs: Vec<GlyphRun>,
    text: String,
}

struct CachedLine {
    line: DocLine,
    /// per part, built for `shaped_epoch`
    shaped: Vec<Vec<Segment>>,
    number: Option<NumberCell>,
    shaped_epoch: u64,
}

impl CachedLine {
    fn new(line: DocLine) -> Self {
        CachedLine {
            line,
            shaped: Vec::new(),
            number: None,
            shaped_epoch: u64::MAX,
        }
    }
    fn parts(&self) -> usize {
        self.line.parts.len().max(1)
    }
}

/// What a pending jump does with its reply.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Jump {
    /// make the first returned line the top, at the part containing this
    /// character offset into the line
    Top { char_in_line: usize },
    /// bottom-align the last returned line
    End,
}

#[derive(Clone, Copy, Default)]
struct Metrics {
    char_w: f32,
    line_h: f32,
    ascent: f32,
    descent: f32,
}

/// One visible row, as laid out by the last frame.
#[derive(Clone, Copy)]
struct RowRef {
    line: usize,
    part: usize,
    y: f32,
}

/// Geometry of the last frame (document coordinates).
#[derive(Default)]
struct Frame {
    content: Rect,
    gutter: Rect,
    /// where text is drawn (clip), right of the gutter, above/left of bars
    text: Rect,
    /// x of column 0 (scrolled)
    text_x: f32,
    rows: Vec<RowRef>,
    v_track: Option<Rect>,
    v_thumb: Rect,
    h_track: Option<Rect>,
    h_thumb: Rect,
    gutter_style: Option<Rc<ComputedStyle>>,
    base_style: Option<Rc<ComputedStyle>>,
    thumb_color: Color,
    track_color: Color,
    selection_color: Color,
}

/// An in-progress scrollbar thumb drag.
#[derive(Clone, Copy)]
struct Drag {
    vertical: bool,
    /// pointer offset from the thumb's start along the track
    grab: f32,
}

/// A copy gathering lines the cache doesn't hold, one request at a time.
struct CopyJob {
    id: u64,
    sel: LogSelection,
    limit: usize,
    text: String,
    lines: usize,
}

/// What a copy comes to.
enum CopyDone {
    /// the host's `on_copy` handles it
    Handler(LogSelection),
    Text(String),
    TooLarge(LogSelection),
}

/// Where a copy's result goes: the event or the frame context.
trait CopySink {
    fn clipboard(&mut self) -> &mut dyn rwg_clipboard::Clipboard;
    fn post_boxed(&mut self, f: Box<dyn FnOnce(&mut rwg_engine::Document)>);
}

impl CopySink for BehaviorCtx<'_> {
    fn clipboard(&mut self) -> &mut dyn rwg_clipboard::Clipboard {
        BehaviorCtx::clipboard(self)
    }
    fn post_boxed(&mut self, f: Box<dyn FnOnce(&mut rwg_engine::Document)>) {
        self.post(f);
    }
}

impl CopySink for BehaviorFrameCtx<'_> {
    fn clipboard(&mut self) -> &mut dyn rwg_clipboard::Clipboard {
        BehaviorFrameCtx::clipboard(self)
    }
    fn post_boxed(&mut self, f: Box<dyn FnOnce(&mut rwg_engine::Document)>) {
        self.post(f);
    }
}

/// A physical line's text: its parts concatenated.
fn line_text(line: &DocLine) -> std::borrow::Cow<'_, str> {
    match line.parts.as_slice() {
        [] => "".into(),
        [one] => one.text.as_str().into(),
        parts => parts
            .iter()
            .map(|p| p.text.as_str())
            .collect::<String>()
            .into(),
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The byte range of `line` (whose text is `text`) inside `sel`, or `None`
/// when the line is outside it.
fn slice_in(sel: &LogSelection, line: &DocLine, text: &str) -> Option<(usize, usize)> {
    let l = line.offset;
    if l < sel.start.line_offset || l > sel.end.line_offset {
        return None;
    }
    let from = if l == sel.start.line_offset {
        floor_boundary(text, sel.start.byte as usize)
    } else {
        0
    };
    let to = if l == sel.end.line_offset {
        floor_boundary(text, sel.end.byte as usize)
    } else {
        text.len()
    };
    Some((from, to.max(from)))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(crate) struct LogView {
    node: NodeId,
    registry: Registry,
    shared: Option<Rc<RefCell<Shared>>>,

    cache: VecDeque<CachedLine>,
    start_known: bool,
    end_known: bool,
    /// top row: the line's byte offset and its part
    top_offset: u64,
    top_part: usize,
    h_off: f32,
    following: bool,
    command_scroll_seen: bool,
    wrap: bool,
    line_numbers: bool,
    /// wrap width last told to the document (`Some(None)` = "no wrap" sent)
    sent_wrap: Option<Option<u32>>,

    next_id: u64,
    pending_fwd: Option<u64>,
    pending_back: Option<u64>,
    pending_jump: Option<(u64, Jump)>,
    /// Rows a scroll asked for beyond the cache's edge - `< 0` above its
    /// first line, `> 0` below its last - still owed: a wheel right after a
    /// jump, before the neighbouring lines arrived, or while the jump itself
    /// is in flight. Paid by `apply_reply` when those lines land; dropped by
    /// a new jump or a reset, and never owed past the document's own edge.
    scroll_debt: i64,

    info: DocumentInfo,
    metrics: Metrics,
    /// bumped when anything that shaped text depends on changes
    epoch: u64,
    style_key: Option<Rc<ComputedStyle>>,
    palette: Vec<(Arc<str>, Rc<ComputedStyle>)>,
    /// wheel remainder, px (sub-row scrolling accumulates)
    wheel_rem: f32,
    drag: Option<Drag>,
    /// pressed action run: (line offset, part, run index)
    pressed: Option<(u64, usize, usize)>,
    /// anchor and focus; equal = collapsed (a click), shown as nothing
    selection: Option<(LogPosition, LogPosition)>,
    /// a mouse drag is extending the selection
    selecting: bool,
    copy_job: Option<CopyJob>,
    /// a copy that finished while applying replies, for `frame_impl` to
    /// deliver; `copy_requested` - `LogViewHandle::copy`
    copy_done: Option<CopyDone>,
    copy_requested: bool,
    frame: Frame,
}

impl LogView {
    pub(crate) fn new(node: NodeId, registry: Registry) -> Self {
        LogView {
            node,
            registry,
            shared: None,
            cache: VecDeque::new(),
            start_known: false,
            end_known: false,
            top_offset: 0,
            top_part: 0,
            h_off: 0.0,
            following: false,
            command_scroll_seen: false,
            wrap: false,
            line_numbers: true,
            sent_wrap: None,
            next_id: 1,
            pending_fwd: None,
            pending_back: None,
            pending_jump: None,
            scroll_debt: 0,
            info: DocumentInfo::default(),
            metrics: Metrics::default(),
            epoch: 0,
            style_key: None,
            palette: Vec::new(),
            wheel_rem: 0.0,
            drag: None,
            pressed: None,
            selection: None,
            selecting: false,
            copy_job: None,
            copy_done: None,
            copy_requested: false,
            frame: Frame::default(),
        }
    }

    // --- cache navigation ---------------------------------------------------

    /// What the visible rows depend on besides geometry: the top row and
    /// the cached window's extent.
    fn view_key(&self) -> (u64, usize, usize, Option<u64>, Option<u64>) {
        (
            self.top_offset,
            self.top_part,
            self.cache.len(),
            self.cache.front().map(|l| l.line.offset),
            self.cache.back().map(|l| l.line.offset),
        )
    }

    fn top_index(&self) -> Option<usize> {
        self.cache
            .binary_search_by_key(&self.top_offset, |l| l.line.offset)
            .ok()
    }

    /// `(line, part)` `n` rows after (`n > 0`) or before (`n < 0`) the given
    /// row, clamped to the cache; plus how many rows were actually moved.
    fn walk(&self, mut line: usize, mut part: usize, n: i64) -> (usize, usize, i64) {
        let mut moved = 0i64;
        if n > 0 {
            while moved < n {
                if part + 1 < self.cache[line].parts() {
                    part += 1;
                } else if line + 1 < self.cache.len() {
                    line += 1;
                    part = 0;
                } else {
                    break;
                }
                moved += 1;
            }
        } else {
            while moved > n {
                if part > 0 {
                    part -= 1;
                } else if line > 0 {
                    line -= 1;
                    part = self.cache[line].parts() - 1;
                } else {
                    break;
                }
                moved -= 1;
            }
        }
        (line, part, moved)
    }

    /// Rows from `(line, part)` to the end of the cache, inclusive.
    fn rows_from(&self, line: usize, part: usize) -> usize {
        let mut n = self.cache[line].parts() - part;
        for l in self.cache.iter().skip(line + 1) {
            n += l.parts();
        }
        n
    }

    /// Rows before `(line, part)` in the cache.
    fn rows_before(&self, line: usize, part: usize) -> usize {
        part + self
            .cache
            .iter()
            .take(line)
            .map(CachedLine::parts)
            .sum::<usize>()
    }

    fn visible_rows(&self) -> usize {
        let h = self.frame.text.h;
        if self.metrics.line_h <= 0.0 || h <= 0.0 {
            return 1;
        }
        ((h / self.metrics.line_h).ceil() as usize).max(1)
    }

    /// Whole rows that fit (for paging and bottom alignment).
    fn full_rows(&self) -> usize {
        if self.metrics.line_h <= 0.0 {
            return 1;
        }
        ((self.frame.text.h / self.metrics.line_h).floor() as usize).max(1)
    }

    fn set_top(&mut self, line: usize, part: usize) {
        if let Some(l) = self.cache.get(line) {
            self.top_offset = l.line.offset;
            self.top_part = part.min(l.parts() - 1);
        }
    }

    /// With the document's end cached, keep the viewport from scrolling past
    /// it: the last row sits at the bottom at most.
    fn clamp_bottom(&mut self) {
        if !self.end_known || self.cache.is_empty() {
            return;
        }
        let Some(t) = self.top_index() else { return };
        let full = self.full_rows();
        if self.rows_from(t, self.top_part) < full {
            let last = self.cache.len() - 1;
            let (l, p, _) = self.walk(last, self.cache[last].parts() - 1, -(full as i64 - 1));
            self.set_top(l, p);
        }
    }

    fn at_bottom(&self) -> bool {
        let Some(t) = self.top_index() else {
            return false;
        };
        self.end_known && self.rows_from(t, self.top_part) <= self.full_rows()
    }

    fn bottom_align(&mut self) {
        if self.cache.is_empty() {
            return;
        }
        let last = self.cache.len() - 1;
        let full = self.full_rows();
        let (l, p, _) = self.walk(last, self.cache[last].parts() - 1, -(full as i64 - 1));
        self.set_top(l, p);
    }

    /// Scroll by `n` rows (negative = up).
    fn scroll_rows(&mut self, n: i64) {
        if n == 0 {
            return;
        }
        // a jump in flight replaces the cache: scroll its result instead
        if self.pending_jump.is_some() {
            self.scroll_debt += n;
            if n < 0 {
                self.set_following(false);
            }
            return;
        }
        let Some(t) = self.top_index() else { return };
        let (l, p, moved) = self.walk(t, self.top_part, n);
        self.set_top(l, p);
        self.clamp_bottom();
        // the rest is owed until the cache grows that way - unless the
        // cache's edge is the document's
        let short = n - moved;
        self.scroll_debt = if (short < 0 && !self.start_known) || (short > 0 && !self.end_known) {
            self.scroll_debt + short
        } else {
            0
        };
        if n < 0 {
            self.set_following(false);
        } else if self.at_bottom() {
            self.set_following(true);
        }
    }

    fn set_following(&mut self, on: bool) {
        if self.following != on {
            self.following = on;
            if let Some(s) = &self.shared {
                let mut s = s.borrow_mut();
                s.following = on;
                s.document.set_follow(on);
            }
        }
    }

    // --- requests -----------------------------------------------------------

    fn send(&mut self, anchor: LineAnchor, direction: Direction, count: usize) -> Option<u64> {
        let shared = self.shared.clone()?;
        let id = self.next_id;
        self.next_id += 1;
        shared.borrow_mut().document.request(LinesRequest {
            id,
            anchor,
            direction,
            count: count.max(1),
        });
        Some(id)
    }

    fn cancel(&mut self, id: Option<u64>) {
        if let (Some(id), Some(s)) = (id, &self.shared) {
            s.borrow_mut().document.cancel(id);
        }
    }

    /// Replace the cache with what's at `anchor`.
    fn jump(&mut self, anchor: LineAnchor, how: Jump) {
        self.scroll_debt = 0;
        let fetch = self.visible_rows() * FETCH_SCREENS + 1;
        let fwd = self.pending_fwd.take();
        self.cancel(fwd);
        let back = self.pending_back.take();
        self.cancel(back);
        let old = self.pending_jump.take().map(|(id, _)| id);
        self.cancel(old);
        let direction = match anchor {
            LineAnchor::End => Direction::Backward,
            _ => Direction::Forward,
        };
        if let Some(id) = self.send(anchor, direction, fetch) {
            self.pending_jump = Some((id, how));
        }
    }

    fn jump_to_end(&mut self) {
        self.set_following(true);
        self.jump(LineAnchor::End, Jump::End);
    }

    /// Re-request around the current top (wrap width or line indices
    /// changed): same line, the part holding the same first character.
    fn reload_at_top(&mut self) {
        let char_in_line = self
            .top_index()
            .map(|t| {
                self.cache[t].line.parts[..self.top_part.min(self.cache[t].line.parts.len())]
                    .iter()
                    .map(|p| p.text.chars().count())
                    .sum()
            })
            .unwrap_or(0);
        if self.following {
            self.jump(LineAnchor::End, Jump::End);
        } else {
            self.jump(
                LineAnchor::Offset(self.top_offset),
                Jump::Top { char_in_line },
            );
        }
    }

    /// Keep enough lines cached around the viewport; trim far ones.
    fn prefetch(&mut self) {
        if self.shared.is_none() || self.pending_jump.is_some() {
            return;
        }
        let Some(t) = self.top_index() else {
            if self.cache.is_empty() && self.start_known && self.end_known {
                return; // an empty document - wait for it to grow
            }
            // nothing usable cached (first frame, or a reset): load the top
            if self.following {
                self.jump_to_end();
            } else {
                self.jump(
                    LineAnchor::Offset(self.top_offset),
                    Jump::Top { char_in_line: 0 },
                );
            }
            return;
        };
        let vis = self.visible_rows();
        let fetch = vis * FETCH_SCREENS + 1;
        if self.rows_from(t, self.top_part) < vis * FETCH_SCREENS
            && !self.end_known
            && self.pending_fwd.is_none()
        {
            let from = self.cache.back().map_or(0, |l| l.line.offset + 1);
            self.pending_fwd = self.send(LineAnchor::Offset(from), Direction::Forward, fetch);
        }
        if self.rows_before(t, self.top_part) < vis
            && !self.start_known
            && self.pending_back.is_none()
        {
            let before = self.cache.front().map_or(0, |l| l.line.offset);
            self.pending_back = self.send(LineAnchor::Offset(before), Direction::Backward, fetch);
        }
        // trim far lines (keeping the pending requests' anchors valid: a
        // trimmed end simply becomes "unknown" again)
        let keep = vis * KEEP_SCREENS;
        if t > keep && self.pending_back.is_none() {
            let drop_n = t - keep;
            self.cache.drain(..drop_n);
            self.start_known = false;
        }
        if let Some(t) = self.top_index()
            && self.cache.len() > t + vis + keep
            && self.pending_fwd.is_none()
        {
            self.cache.truncate(t + vis + keep);
            self.end_known = false;
        }
    }

    fn apply_reply(&mut self, r: LinesReply) {
        if self.copy_job.as_ref().is_some_and(|j| j.id == r.id) {
            self.copy_reply(r);
            return;
        }
        if self.pending_jump.map(|(id, _)| id) == Some(r.id) {
            let (_, how) = self.pending_jump.take().expect("checked");
            self.cache = r.lines.into_iter().map(CachedLine::new).collect();
            self.start_known = r.reached_start;
            self.end_known = r.reached_end;
            match how {
                Jump::End => {
                    self.bottom_align();
                }
                Jump::Top { char_in_line } => {
                    if self.cache.is_empty() {
                        if !r.reached_start {
                            // anchored past the end of a non-empty document -
                            // show its end instead
                            self.jump_to_end();
                        }
                        // else: the document is empty; `prefetch` waits for
                        // `apply_info` to report growth
                        return;
                    }
                    let first = &self.cache[0];
                    let mut part = 0;
                    let mut chars = 0;
                    for (i, p) in first.line.parts.iter().enumerate() {
                        let n = p.text.chars().count();
                        if char_in_line < chars + n || i + 1 == first.line.parts.len() {
                            part = i;
                            break;
                        }
                        chars += n;
                    }
                    self.set_top(0, part);
                    self.clamp_bottom();
                }
            }
            self.pay_scroll_debt();
            return;
        }
        if self.pending_fwd == Some(r.id) {
            self.pending_fwd = None;
            if let Some(first) = r.lines.first() {
                let from = first.offset;
                while self.cache.back().is_some_and(|l| l.line.offset >= from) {
                    self.cache.pop_back();
                }
            }
            self.cache.extend(r.lines.into_iter().map(CachedLine::new));
            self.end_known = r.reached_end;
            if self.following {
                self.bottom_align();
            }
            if self.scroll_debt > 0 {
                self.pay_scroll_debt();
            }
            return;
        }
        if self.pending_back == Some(r.id) {
            self.pending_back = None;
            let top = self.top_offset;
            if let Some(last) = r.lines.last() {
                let to = last.offset;
                while self.cache.front().is_some_and(|l| l.line.offset <= to) {
                    self.cache.pop_front();
                }
            }
            for l in r.lines.into_iter().rev() {
                self.cache.push_front(CachedLine::new(l));
            }
            self.start_known = r.reached_start;
            // the top line didn't move; its index in the cache did
            self.top_offset = top;
            if self.scroll_debt < 0 {
                self.pay_scroll_debt();
            }
        }
        // anything else is a stale reply - dropped
    }

    /// Scroll by what an earlier scroll couldn't (`scroll_debt`), now that
    /// more lines are cached; whatever still doesn't fit stays owed.
    fn pay_scroll_debt(&mut self) {
        let debt = std::mem::take(&mut self.scroll_debt);
        if debt != 0 {
            self.scroll_rows(debt);
        }
    }

    fn apply_info(&mut self, info: DocumentInfo) {
        let old = self.info;
        self.info = info;
        if info.line_count.is_some() && old.line_count.is_none() {
            // indices are known now: refetch so the gutter shows them
            self.reload_at_top();
            return;
        }
        if info.size != old.size && self.cache.is_empty() {
            // was empty (or never loaded): let `prefetch` load it
            self.start_known = false;
            self.end_known = false;
        } else if info.size != old.size && self.end_known {
            // the document grew (or shrank): the last line may have changed
            // and more may follow it - refetch the tail
            self.end_known = false;
            if self.pending_fwd.is_none()
                && self.pending_jump.is_none()
                && let Some(last) = self.cache.back().map(|l| l.line.offset)
            {
                let fetch = self.visible_rows() * FETCH_SCREENS + 1;
                self.pending_fwd = self.send(LineAnchor::Offset(last), Direction::Forward, fetch);
            }
        }
    }

    fn apply_command(&mut self, c: Command) {
        match c {
            Command::SetWrap(on) => {
                if self.wrap != on {
                    self.wrap = on;
                    self.h_off = 0.0;
                    // the width itself is (re)sent from `on_frame`
                }
            }
            Command::SetLineNumbers(on) => {
                self.line_numbers = on;
            }
            Command::SetFollow(on) => {
                if on {
                    self.jump_to_end();
                } else {
                    self.set_following(false);
                }
            }
            Command::ScrollTo(anchor) => {
                self.command_scroll_seen = true;
                if anchor == LineAnchor::End {
                    self.jump_to_end();
                } else {
                    self.set_following(false);
                    self.jump(anchor, Jump::Top { char_in_line: 0 });
                }
            }
            Command::Select(sel) => {
                self.selection = sel.map(|s| (s.start, s.end));
                self.selecting = false;
            }
            Command::Copy => self.copy_requested = true,
            Command::Reset => {
                // the text changed under the bookmarks
                self.selection = None;
                self.selecting = false;
                self.copy_job = None;
                self.scroll_debt = 0;
                self.cache.clear();
                self.start_known = false;
                self.end_known = false;
                self.pending_fwd = None;
                self.pending_back = None;
                self.pending_jump = None;
            }
        }
    }

    // --- styles & shaping ---------------------------------------------------

    fn run_style(
        &mut self,
        ctx: &mut BehaviorFrameCtx<'_>,
        class: &Arc<str>,
    ) -> Option<Rc<ComputedStyle>> {
        let fresh = ctx.virtual_style("run", &[class])?;
        match self.palette.iter_mut().find(|(c, _)| c == class) {
            Some((_, s)) => {
                if !Rc::ptr_eq(s, &fresh) {
                    *s = Rc::clone(&fresh);
                    self.epoch += 1;
                }
            }
            None => self.palette.push((Arc::clone(class), Rc::clone(&fresh))),
        }
        Some(fresh)
    }

    /// (Re)shape a cached line's parts and gutter number if stale.
    fn shape_line(&mut self, ctx: &mut BehaviorFrameCtx<'_>, idx: usize, base: &Rc<ComputedStyle>) {
        if self.cache[idx].shaped_epoch == self.epoch {
            return;
        }
        // borrow the parts out of the cache while shaping (shape_part needs
        // `&mut self` for the palette) instead of cloning them
        let parts: Vec<LinePart> = std::mem::take(&mut self.cache[idx].line.parts);
        let mut shaped = Vec::with_capacity(parts.len());
        for part in &parts {
            shaped.push(self.shape_part(ctx, part, base));
        }
        self.cache[idx].line.parts = parts;
        let number = self.cache[idx]
            .line
            .index
            .map_or_else(|| UNKNOWN_NUMBER.to_string(), |i| (i + 1).to_string());
        let s = ctx.measure.shape(&number, base);
        let cl = &mut self.cache[idx];
        cl.number = Some(NumberCell {
            width: if s.width > 0.0 {
                s.width
            } else {
                number.chars().count() as f32 * self.metrics.char_w
            },
            glyphs: s.runs,
            text: number,
        });
        cl.shaped = shaped;
        cl.shaped_epoch = self.epoch;
    }

    fn shape_part(
        &mut self,
        ctx: &mut BehaviorFrameCtx<'_>,
        part: &LinePart,
        base: &Rc<ComputedStyle>,
    ) -> Vec<Segment> {
        let text = part.text.as_str();
        let mut segs = Vec::new();
        let mut col = 0u32;
        let mut pos = 0usize;
        let mut push = |ctx: &mut BehaviorFrameCtx<'_>,
                        range: std::ops::Range<usize>,
                        run: Option<usize>,
                        style: Rc<ComputedStyle>| {
            let Some(slice) = text.get(range.clone()) else {
                return;
            };
            if slice.is_empty() {
                return;
            }
            let cols = slice.chars().count() as u32;
            let shaped = ctx.measure.shape(slice, &style);
            segs.push(Segment {
                col,
                cols,
                run,
                style,
                glyphs: shaped.runs,
                range: range.start as u32..range.end as u32,
            });
            col += cols;
        };
        for (i, r) in part.runs.iter().enumerate() {
            let (s, e) = (
                r.range.start as usize,
                (r.range.end as usize).min(text.len()),
            );
            if s < pos || s >= e {
                continue; // overlapping or empty - skip, keep going
            }
            if s > pos {
                push(ctx, pos..s, None, Rc::clone(base));
            }
            let style = match &r.style {
                Some(class) => self
                    .run_style(ctx, class)
                    .unwrap_or_else(|| Rc::clone(base)),
                None => Rc::clone(base),
            };
            push(ctx, s..e, Some(i), style);
            pos = e;
        }
        if pos < text.len() {
            push(ctx, pos..text.len(), None, Rc::clone(base));
        }
        segs
    }

    // --- hit testing -------------------------------------------------------

    /// The row and column under document point `p`, if it's over text.
    fn cell_at(&self, p: Point) -> Option<(RowRef, usize)> {
        if !self.frame.text.contains(p) || self.metrics.line_h <= 0.0 {
            return None;
        }
        let i = ((p.y - self.frame.text.y) / self.metrics.line_h).floor() as usize;
        let row = *self.frame.rows.get(i)?;
        let col = ((p.x - self.frame.text_x) / self.metrics.char_w.max(0.1)).floor();
        (col >= 0.0).then_some((row, col as usize))
    }

    /// The position at column `col` of a visible row (past its end: the end).
    fn position_in_row(&self, row: RowRef, col: usize) -> LogPosition {
        let line = &self.cache[row.line].line;
        let before: usize = line.parts[..row.part.min(line.parts.len())]
            .iter()
            .map(|p| p.text.len())
            .sum();
        let text = line.parts.get(row.part).map_or("", |p| p.text.as_str());
        let b = text.char_indices().nth(col).map_or(text.len(), |(i, _)| i);
        LogPosition::new(line.offset, (before + b) as u32)
    }

    /// The position between characters nearest to `p`, clamped to the
    /// visible rows: above them, the first row's start; below, the last
    /// row's end.
    fn position_at(&self, p: Point) -> Option<LogPosition> {
        let rows = &self.frame.rows;
        let last = rows.len().checked_sub(1)?;
        if self.metrics.line_h <= 0.0 {
            return None;
        }
        let t = self.frame.text;
        if p.y < t.y {
            return Some(self.position_in_row(rows[0], 0));
        }
        let i = ((p.y - t.y) / self.metrics.line_h).floor() as usize;
        if i > last {
            return Some(self.position_in_row(rows[last], usize::MAX));
        }
        let col = ((p.x - self.frame.text_x) / self.metrics.char_w.max(0.1))
            .round()
            .max(0.0) as usize;
        Some(self.position_in_row(rows[i], col))
    }

    /// The word (or the single non-word character) under `p`, as a range.
    fn word_at(&self, p: Point) -> Option<(LogPosition, LogPosition)> {
        let (row, col) = self.cell_at(p)?;
        let at = self.position_in_row(row, col);
        let line = &self.cache[row.line].line;
        let text = line_text(line);
        let i = floor_boundary(&text, at.byte as usize);
        let Some(c) = text[i..].chars().next() else {
            return Some((at, at)); // past the end of the line
        };
        if !is_word(c) {
            let end = i + c.len_utf8();
            return Some((at, LogPosition::new(line.offset, end as u32)));
        }
        let start = text[..i]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| is_word(c))
            .last()
            .map_or(i, |(j, _)| j);
        let end = text[i..]
            .char_indices()
            .find(|&(_, c)| !is_word(c))
            .map_or(text.len(), |(j, _)| i + j);
        Some((
            LogPosition::new(line.offset, start as u32),
            LogPosition::new(line.offset, end as u32),
        ))
    }

    /// The whole physical line under `p`.
    fn line_range_at(&self, p: Point) -> Option<(LogPosition, LogPosition)> {
        let (row, _) = self.cell_at(p)?;
        let line = &self.cache[row.line].line;
        let len = line.parts.iter().map(|p| p.text.len()).sum::<usize>();
        Some((
            LogPosition::new(line.offset, 0),
            LogPosition::new(line.offset, len as u32),
        ))
    }

    /// The selection as a non-empty range.
    fn selection_range(&self) -> Option<LogSelection> {
        let (a, f) = self.selection?;
        let s = LogSelection::new(a, f);
        (!s.is_empty()).then_some(s)
    }

    // --- copy ---------------------------------------------------------------

    /// The selected text from the cache: `None` when the cache doesn't hold
    /// the whole range, `Some(Err)` when it's over `limit` bytes.
    fn gather_cached(&self, sel: &LogSelection, limit: usize) -> Option<Result<String, ()>> {
        if self.cache.is_empty() {
            return (self.start_known && self.end_known).then(|| Ok(String::new()));
        }
        let off = |l: &CachedLine| l.line.offset;
        let si = match self.cache.binary_search_by_key(&sel.start.line_offset, off) {
            Ok(i) => i,
            Err(0) if self.start_known => 0,
            _ => return None,
        };
        let ei = match self.cache.binary_search_by_key(&sel.end.line_offset, off) {
            Ok(i) => i,
            Err(i) if i == self.cache.len() && self.end_known => i - 1,
            _ => return None,
        };
        let mut out = String::new();
        for (n, cl) in self.cache.range(si..=ei.max(si)).enumerate() {
            let text = line_text(&cl.line);
            let Some((a, b)) = slice_in(sel, &cl.line, &text) else {
                continue;
            };
            if n > 0 {
                out.push('\n');
            }
            out.push_str(&text[a..b]);
            if out.len() > limit {
                return Some(Err(()));
            }
        }
        Some(Ok(out))
    }

    /// Begin a copy of the selection: done at once (handler, cached text, too
    /// large), or a `CopyJob` that finishes in a later frame.
    fn start_copy(&mut self) -> Option<CopyDone> {
        let sel = self.selection_range()?;
        let shared = self.shared.clone()?;
        if shared.borrow().on_copy.is_some() {
            return Some(CopyDone::Handler(sel));
        }
        let limit = shared.borrow().copy_limit;
        if let Some(old) = self.copy_job.take() {
            self.cancel(Some(old.id));
        }
        match self.gather_cached(&sel, limit) {
            Some(Ok(text)) => Some(CopyDone::Text(text)),
            Some(Err(())) => Some(CopyDone::TooLarge(sel)),
            None => {
                let id = self.send(
                    LineAnchor::Offset(sel.start.line_offset),
                    Direction::Forward,
                    COPY_CHUNK,
                )?;
                self.copy_job = Some(CopyJob {
                    id,
                    sel,
                    limit,
                    text: String::new(),
                    lines: 0,
                });
                None
            }
        }
    }

    /// The next chunk of a copy: append it, then finish or ask for more.
    fn copy_reply(&mut self, r: LinesReply) {
        let Some(mut job) = self.copy_job.take() else {
            return;
        };
        let mut done = r.reached_end || r.lines.is_empty();
        let mut last = None;
        for line in &r.lines {
            if line.offset > job.sel.end.line_offset {
                done = true;
                break;
            }
            last = Some(line.offset);
            let text = line_text(line);
            let Some((a, b)) = slice_in(&job.sel, line, &text) else {
                continue;
            };
            if job.lines > 0 {
                job.text.push('\n');
            }
            job.text.push_str(&text[a..b]);
            job.lines += 1;
            if job.text.len() > job.limit {
                self.copy_done = Some(CopyDone::TooLarge(job.sel));
                return;
            }
        }
        match (done, last) {
            (false, Some(l)) => {
                if let Some(id) =
                    self.send(LineAnchor::Offset(l + 1), Direction::Forward, COPY_CHUNK)
                {
                    job.id = id;
                    self.copy_job = Some(job);
                }
            }
            _ => self.copy_done = Some(CopyDone::Text(job.text)),
        }
    }

    /// Put a finished copy where it goes.
    fn deliver(&self, done: CopyDone, sink: &mut dyn CopySink) {
        let shared = self.shared.clone();
        match done {
            CopyDone::Text(text) => {
                let _ = sink.clipboard().set_text(&text);
            }
            CopyDone::Handler(sel) | CopyDone::TooLarge(sel) => {
                let too_large = matches!(done, CopyDone::TooLarge(_));
                let Some(shared) = shared else { return };
                sink.post_boxed(Box::new(move |doc| {
                    // take the callback out while it runs (it may use the handle)
                    let cb = {
                        let mut s = shared.borrow_mut();
                        if too_large {
                            s.on_copy_too_large.take()
                        } else {
                            s.on_copy.take()
                        }
                    };
                    let Some(mut cb) = cb else {
                        if too_large {
                            let limit = shared.borrow().copy_limit;
                            doc.diagnostics().emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Warn,
                                "logview.copy",
                                format!(
                                    "selection exceeds the copy limit ({limit} bytes); \
                                     nothing copied (LogViewHandle::on_copy_too_large)"
                                ),
                            ));
                        }
                        return;
                    };
                    cb(doc, &sel);
                    let mut s = shared.borrow_mut();
                    let slot = if too_large {
                        &mut s.on_copy_too_large
                    } else {
                        &mut s.on_copy
                    };
                    if slot.is_none() {
                        *slot = Some(cb);
                    }
                }));
            }
        }
    }

    /// The segment (with a run) under `p`, and its on-screen rect.
    fn run_at(&self, p: Point) -> Option<(RowRef, &Segment, Rect)> {
        let (row, col) = self.cell_at(p)?;
        let cl = self.cache.get(row.line)?;
        let seg = cl.shaped.get(row.part)?.iter().find(|s| {
            s.run.is_some() && (s.col as usize) <= col && col < (s.col + s.cols) as usize
        })?;
        let r = Rect::new(
            self.frame.text_x + seg.col as f32 * self.metrics.char_w,
            row.y,
            seg.cols as f32 * self.metrics.char_w,
            self.metrics.line_h,
        );
        Some((row, seg, r.intersection(self.frame.text).unwrap_or(r)))
    }

    fn run_data(&self, row: RowRef, seg: &Segment) -> Option<&crate::document::TextRun> {
        self.cache
            .get(row.line)?
            .line
            .parts
            .get(row.part)?
            .runs
            .get(seg.run?)
    }

    // --- scrollbars ---------------------------------------------------------

    /// Vertical thumb position (0..=1) and size (fraction of the track).
    fn v_thumb_fraction(&self) -> (f32, f32) {
        if self.following {
            return (1.0, self.thumb_size_fraction());
        }
        let size = self.thumb_size_fraction();
        let top_index = self.top_index().and_then(|t| self.cache[t].line.index);
        let pos = match (self.info.line_count, top_index) {
            (Some(n), Some(i)) if n > 1 => {
                let span = (n as f32 - self.full_rows() as f32).max(1.0);
                (i as f32 / span).clamp(0.0, 1.0)
            }
            _ if self.info.size > 0 => {
                (self.top_offset as f32 / self.info.size as f32).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        (pos, size)
    }

    fn thumb_size_fraction(&self) -> f32 {
        let vis = self.full_rows() as f32;
        if let Some(n) = self.info.line_count {
            return (vis / (n as f32).max(vis)).clamp(0.0, 1.0);
        }
        // byte span of the visible rows over the file size
        if self.info.size == 0 {
            return 1.0;
        }
        let Some(t) = self.top_index() else {
            return 0.1;
        };
        let (l, _, _) = self.walk(t, self.top_part, vis as i64);
        let end = if l + 1 < self.cache.len() {
            self.cache[l + 1].line.offset
        } else {
            self.info.size
        };
        ((end.saturating_sub(self.top_offset)) as f32 / self.info.size as f32).clamp(0.0, 1.0)
    }

    fn content_cols(&self) -> f32 {
        let longest_cached = self
            .cache
            .iter()
            .flat_map(|l| l.line.parts.iter())
            .map(|p| p.text.chars().count())
            .max()
            .unwrap_or(0) as f32;
        longest_cached.max(self.info.longest_line as f32)
    }

    fn max_h_off(&self) -> f32 {
        if self.wrap {
            return 0.0;
        }
        (self.content_cols() * self.metrics.char_w + self.metrics.char_w - self.frame.text.w)
            .max(0.0)
    }

    /// Jump to the position a vertical thumb at `f` (0..=1) stands for.
    fn seek_fraction(&mut self, f: f32) {
        if f >= 0.999 {
            self.jump_to_end();
            return;
        }
        self.set_following(false);
        let anchor = match self.info.line_count {
            Some(n) => {
                let span = (n as f32 - self.full_rows() as f32).max(0.0);
                LineAnchor::Index((f.max(0.0) * span).round() as u64)
            }
            None => LineAnchor::Offset((f.max(0.0) as f64 * self.info.size as f64) as u64),
        };
        self.jump(anchor, Jump::Top { char_in_line: 0 });
    }

    // --- layout (on_frame) --------------------------------------------------

    fn layout(&mut self, ctx: &mut BehaviorFrameCtx<'_>, content: Rect, base: Rc<ComputedStyle>) {
        let m = self.metrics;
        let gutter_style = ctx.virtual_style("gutter", &[]);
        let sb = rwg_paint::ScrollbarStyle::of(&base);
        let bar = sb.thickness.max(0.0);

        // gutter width: digits of the largest number it may show
        let max_index = self
            .cache
            .iter()
            .filter_map(|l| l.line.index)
            .max()
            .map_or(0, |i| i + 1);
        let digits = (self
            .info
            .line_count
            .unwrap_or(0)
            .max(max_index)
            .to_string()
            .len())
        .max(MIN_DIGITS);
        let gutter_w = if self.line_numbers {
            (digits as f32 + 2.0) * m.char_w
        } else {
            0.0
        };
        let pad = m.char_w * 0.5;

        // vertical bar unless everything fits and both ends are known
        let whole = self.start_known
            && self.end_known
            && self.cache.iter().map(CachedLine::parts).sum::<usize>() as f32 * m.line_h
                <= content.h;
        let v_bar = !whole && bar > 0.0;
        let text_w = (content.w - gutter_w - pad - if v_bar { bar } else { 0.0 }).max(0.0);
        let h_bar = !self.wrap && bar > 0.0 && self.content_cols() * m.char_w + m.char_w > text_w;
        let text_h = (content.h - if h_bar { bar } else { 0.0 }).max(0.0);
        let text = Rect::new(content.x + gutter_w + pad, content.y, text_w, text_h);
        self.frame.text = text;
        self.h_off = self.h_off.clamp(0.0, self.max_h_off());

        // wrap width in columns, sent to the document when it changes
        let want = self
            .wrap
            .then(|| ((text_w / m.char_w.max(0.1)).floor() as u32).max(1));
        if self.sent_wrap != Some(want) {
            let first = self.sent_wrap.is_none();
            self.sent_wrap = Some(want);
            if let Some(s) = &self.shared {
                s.borrow_mut().document.set_wrap(want);
            }
            if !first {
                self.reload_at_top();
            }
        }

        // visible rows
        let mut rows = Vec::new();
        if let Some(t) = self.top_index() {
            let vis = self.visible_rows();
            let (mut line, mut part) = (t, self.top_part);
            for i in 0..vis {
                self.shape_line(ctx, line, &base);
                rows.push(RowRef {
                    line,
                    part,
                    y: text.y + i as f32 * m.line_h,
                });
                let (l, p, moved) = self.walk(line, part, 1);
                if moved == 0 {
                    break;
                }
                line = l;
                part = p;
            }
        }

        let frame = &mut self.frame;
        frame.content = content;
        frame.gutter = Rect::new(content.x, content.y, gutter_w, content.h);
        frame.text_x = text.x - self.h_off;
        frame.rows = rows;
        frame.gutter_style = gutter_style;
        frame.thumb_color = sb.thumb_color;
        frame.track_color = sb.track_color;

        frame.v_track = v_bar.then(|| Rect::new(content.right() - bar, content.y, bar, text_h));
        frame.h_track =
            h_bar.then(|| Rect::new(text.x - pad, content.bottom() - bar, text_w + pad, bar));
        frame.base_style = Some(base);
        // only needed to paint one
        if self.selection.is_some() {
            // `log-view::selection` (ADR-0194)
            self.frame.selection_color = ctx
                .pseudo_style("selection")
                .map_or(Color::TRANSPARENT, |s| s.background_color);
        }

        let (pos, size) = self.v_thumb_fraction();
        if let Some(tr) = self.frame.v_track {
            let th = (tr.h * size).max(MIN_THUMB).min(tr.h);
            self.frame.v_thumb = Rect::new(tr.x, tr.y + pos * (tr.h - th), tr.w, th);
        }
        if let Some(tr) = self.frame.h_track {
            let total = self.content_cols() * m.char_w + m.char_w;
            let tw = (tr.w * (text_w / total.max(1.0))).max(MIN_THUMB).min(tr.w);
            let max = self.max_h_off().max(1.0);
            self.frame.h_thumb = Rect::new(tr.x + (self.h_off / max) * (tr.w - tw), tr.y, tw, tr.h);
        }
    }

    fn metrics_for(ctx: &mut BehaviorFrameCtx<'_>, base: &ComputedStyle) -> Metrics {
        // a monospace cell: the advance of "0"; the line box from the font
        // (or `line-height` when the author set a larger one)
        let s = ctx.measure.shape("0000000000", base);
        let char_w = if s.width > 0.0 {
            s.width / 10.0
        } else {
            base.font_size * 0.6
        };
        let natural = if s.line_height() > 0.0 {
            s.line_height()
        } else {
            base.font_size * 1.2
        };
        let line_h = base.line_height_px().max(natural).ceil().max(1.0);
        Metrics {
            char_w,
            line_h,
            ascent: if s.ascent > 0.0 {
                s.ascent
            } else {
                base.font_size * 0.8
            },
            descent: if s.descent > 0.0 {
                s.descent
            } else {
                base.font_size * 0.2
            },
        }
    }

    /// Mark the view for a repaint from an event handler.
    fn changed(&self, ctx: &mut BehaviorCtx<'_>) {
        ctx.request_paint_subtree(self.node);
    }

    fn on_mouse_down(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let Some(m) = event.mouse() else { return };
        if m.button != rwg_engine::events::MouseButton::Left {
            return;
        }
        let p = ctx.document_point(node, m.pos);
        if self.frame.v_track.is_some_and(|t| t.contains(p)) {
            event.prevent_default();
            let th = self.frame.v_thumb;
            if th.contains(p) {
                self.drag = Some(Drag {
                    vertical: true,
                    grab: p.y - th.y,
                });
                ctx.post(move |doc| {
                    doc.set_pointer_capture(node);
                });
            } else {
                let page = self.full_rows().saturating_sub(1).max(1) as i64;
                self.scroll_rows(if p.y < th.y { -page } else { page });
            }
            self.changed(ctx);
            return;
        }
        if let Some(tr) = self.frame.h_track.filter(|t| t.contains(p)) {
            event.prevent_default();
            let th = self.frame.h_thumb;
            if th.contains(p) {
                self.drag = Some(Drag {
                    vertical: false,
                    grab: p.x - th.x,
                });
                ctx.post(move |doc| {
                    doc.set_pointer_capture(node);
                });
            } else {
                let page = (tr.w * 0.9).max(self.metrics.char_w);
                self.h_off = (self.h_off + if p.x < th.x { -page } else { page })
                    .clamp(0.0, self.max_h_off());
            }
            self.changed(ctx);
            return;
        }
        if self.frame.text.contains(p) {
            let range = match m.detail {
                2 => self.word_at(p),
                d if d >= 3 => self.line_range_at(p),
                _ => self.position_at(p).map(|at| match self.selection {
                    Some((anchor, _)) if m.mods.shift => (anchor, at),
                    _ => (at, at),
                }),
            };
            if let Some(r) = range {
                self.selection = Some(r);
                self.selecting = m.detail <= 1;
                if self.selecting {
                    ctx.post(move |doc| {
                        doc.set_pointer_capture(node);
                    });
                }
                self.changed(ctx);
            }
        }
        self.pressed = self.run_at(p).and_then(|(row, seg, _)| {
            self.run_data(row, seg)
                .filter(|r| r.action.is_some())
                .map(|_| {
                    (
                        self.cache[row.line].line.offset,
                        row.part,
                        seg.run.unwrap_or(0),
                    )
                })
        });
    }

    /// A selection or thumb drag ends without the release that ends it -
    /// the capture was lost, or the button went up where the view didn't
    /// see it - as that release would end it.
    fn drag_lost(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let selecting = std::mem::take(&mut self.selecting);
        if selecting && self.selection_range().is_none() {
            self.selection = None;
        }
        if self.drag.take().is_some() || selecting {
            ctx.post(move |doc| {
                doc.release_pointer_capture(node);
            });
            self.changed(ctx);
        }
    }

    fn on_mouse_move(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if (self.selecting || self.drag.is_some())
            && event
                .mouse()
                .is_some_and(|m| m.buttons & rwg_engine::events::buttons::LEFT == 0)
        {
            self.drag_lost(node, ctx);
            return;
        }
        if self.selecting {
            let Some(m) = event.mouse() else { return };
            let p = ctx.document_point(node, m.pos);
            // past the top / bottom: scroll toward the pointer, faster the
            // further away it is
            let t = self.frame.text;
            let lh = self.metrics.line_h.max(1.0);
            if p.y < t.y {
                self.scroll_rows(-(((t.y - p.y) / lh).ceil() as i64).max(1));
            } else if p.y > t.bottom() {
                self.scroll_rows((((p.y - t.bottom()) / lh).ceil() as i64).max(1));
            }
            if let (Some((anchor, focus)), Some(at)) = (self.selection, self.position_at(p))
                && at != focus
            {
                self.selection = Some((anchor, at));
                self.pressed = None; // a drag, not a click on a run
                self.changed(ctx);
            }
            return;
        }
        let Some(drag) = self.drag else { return };
        let Some(m) = event.mouse() else { return };
        let p = ctx.document_point(node, m.pos);
        if drag.vertical {
            let (Some(tr), th) = (self.frame.v_track, self.frame.v_thumb) else {
                return;
            };
            let travel = (tr.h - th.h).max(1.0);
            let f = ((p.y - drag.grab - tr.y) / travel).clamp(0.0, 1.0);
            let (cur, _) = self.v_thumb_fraction();
            // only re-seek once the thumb moved by at least a pixel
            if ((f - cur) * travel).abs() >= 1.0 {
                self.seek_fraction(f);
                self.frame.v_thumb.y = tr.y + f * travel;
                self.changed(ctx);
            }
        } else {
            let (Some(tr), th) = (self.frame.h_track, self.frame.h_thumb) else {
                return;
            };
            let travel = (tr.w - th.w).max(1.0);
            let f = ((p.x - drag.grab - tr.x) / travel).clamp(0.0, 1.0);
            self.h_off = f * self.max_h_off();
            self.changed(ctx);
        }
    }

    fn on_mouse_up(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if std::mem::take(&mut self.selecting) {
            ctx.post(move |doc| {
                doc.release_pointer_capture(node);
            });
            if self.selection_range().is_none() {
                self.selection = None; // a plain click
            }
        }
        if self.drag.take().is_some() {
            ctx.post(move |doc| {
                doc.release_pointer_capture(node);
            });
            return;
        }
        let Some(pressed) = self.pressed.take() else {
            return;
        };
        let Some(m) = event.mouse() else { return };
        let p = ctx.document_point(node, m.pos);
        let Some((row, seg, _)) = self.run_at(p) else {
            return;
        };
        let line = &self.cache[row.line].line;
        if (line.offset, row.part, seg.run.unwrap_or(usize::MAX)) != pressed {
            return; // released somewhere else
        }
        let Some(action) = self.run_data(row, seg).and_then(|r| r.action.clone()) else {
            return;
        };
        let column = self.cell_at(p).map_or(seg.col as usize, |(_, c)| c);
        let ev = LineAction {
            line_offset: line.offset,
            line_index: line.index,
            part: row.part,
            column,
            action,
        };
        let Some(shared) = self.shared.clone() else {
            return;
        };
        ctx.post(move |doc| {
            // take the callback out while it runs, so it may call back into
            // its own handle
            let cb = shared.borrow_mut().on_action.take();
            if let Some(mut cb) = cb {
                cb(doc, &ev);
                let mut s = shared.borrow_mut();
                if s.on_action.is_none() {
                    s.on_action = Some(cb);
                }
            }
        });
    }

    fn on_key(&mut self, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let Some(k) = event.key() else { return };
        let page = self.full_rows().saturating_sub(1).max(1) as i64;
        let step = self.metrics.char_w * 4.0;
        // Ctrl+A selects all, Ctrl+C / Ctrl+Insert copy (ADR-0082); other
        // Ctrl chords scroll like the plain keys
        if (k.mods.ctrl && !k.mods.alt) || k.mods.meta {
            let handled = match &k.key {
                _ if k.shortcut('a') => {
                    self.selection = Some((LogPosition::START, LogPosition::END));
                    true
                }
                _ if k.shortcut('c') || k.key.is(NamedKey::Insert) => {
                    if let Some(done) = self.start_copy() {
                        self.deliver(done, ctx);
                    }
                    true
                }
                _ => false,
            };
            if handled {
                event.prevent_default();
                self.changed(ctx);
                return;
            }
        }
        if k.key.ch() == Some(' ') {
            self.scroll_rows(page);
            event.prevent_default();
            self.changed(ctx);
            return;
        }
        let Key::Named(named) = k.key else { return };
        match named {
            NamedKey::Escape if self.selection.is_some() => self.selection = None,
            NamedKey::ArrowDown => self.scroll_rows(1),
            NamedKey::ArrowUp => self.scroll_rows(-1),
            NamedKey::PageDown => self.scroll_rows(page),
            NamedKey::PageUp => self.scroll_rows(-page),
            NamedKey::ArrowRight => self.h_off = (self.h_off + step).clamp(0.0, self.max_h_off()),
            NamedKey::ArrowLeft => self.h_off = (self.h_off - step).clamp(0.0, self.max_h_off()),
            NamedKey::Home => {
                self.set_following(false);
                self.h_off = 0.0;
                self.jump(LineAnchor::Offset(0), Jump::Top { char_in_line: 0 });
            }
            NamedKey::End => self.jump_to_end(),
            _ => return,
        }
        event.prevent_default();
        self.changed(ctx);
    }
}

impl Behavior for LogView {
    fn wants_event(&self, ty: &EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::Wheel
                    | EventKind::MouseDown
                    | EventKind::MouseMove
                    | EventKind::MouseUp
                    | EventKind::LostPointerCapture
                    | EventKind::KeyDown
            )
        )
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        let was_following = self.following;
        self.handle_event(node, event, ctx);
        if let Some(s) = &self.shared {
            s.borrow_mut().selection = self.selection_range();
        }
        if self.following != was_following
            && let Some(notifier) = self.follow_changed_notifier(self.following)
        {
            ctx.post(notifier);
        }
    }

    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        self.frame_impl(ctx);
    }

    fn paint(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        self.paint_impl(ctx);
    }

    fn tooltip_at(&self, node: NodeId, p: Point) -> Option<TooltipHit> {
        self.tooltip_impl(node, p)
    }

    fn cursor_at(&self, node: NodeId, p: Point) -> Option<CursorIcon> {
        self.cursor_impl(node, p)
    }
}

impl LogView {
    /// Build a closure that notifies `on_follow_changed` with the current
    /// follow state. The caller must post it to the document with the right
    /// context (`BehaviorCtx::post` from `on_event`, `BehaviorFrameCtx::post`
    /// from `on_frame`).
    #[allow(clippy::type_complexity)]
    fn follow_changed_notifier(&self, now: bool) -> Option<Box<dyn FnOnce(&mut Document)>> {
        let shared = self.shared.clone()?;
        Some(Box::new(move |doc| {
            // take the callback out while it runs (it may use the handle)
            let cb = shared.borrow_mut().on_follow_changed.take();
            if let Some(mut cb) = cb {
                cb(doc, now);
                let mut s = shared.borrow_mut();
                if s.on_follow_changed.is_none() {
                    s.on_follow_changed = Some(cb);
                }
            }
        }))
    }

    fn handle_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        match event.kind() {
            Some(EventKind::Wheel) => {
                let Some(w) = event.wheel() else { return };
                let (dx, dy) = if w.mouse.mods.shift {
                    (w.delta_y + w.delta_x, 0.0)
                } else {
                    (w.delta_x, w.delta_y)
                };
                event.prevent_default();
                if dx != 0.0 {
                    self.h_off = (self.h_off + dx).clamp(0.0, self.max_h_off());
                }
                if dy != 0.0 && self.metrics.line_h > 0.0 {
                    self.wheel_rem += dy;
                    let rows = (self.wheel_rem / self.metrics.line_h).trunc();
                    self.wheel_rem -= rows * self.metrics.line_h;
                    self.scroll_rows(rows as i64);
                }
                self.changed(ctx);
            }
            Some(EventKind::MouseDown) => self.on_mouse_down(node, event, ctx),
            Some(EventKind::MouseMove) => self.on_mouse_move(node, event, ctx),
            Some(EventKind::MouseUp) => self.on_mouse_up(node, event, ctx),
            // after `mouseup`, which ended a drag it saw
            Some(EventKind::LostPointerCapture) => self.drag_lost(node, ctx),
            Some(EventKind::KeyDown) => self.on_key(event, ctx),
            _ => {}
        }
    }

    fn frame_impl(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        if self.shared.is_none() {
            self.shared = self.registry.borrow().get(&self.node).cloned();
            if self.shared.is_none() {
                return; // not bound to a document yet
            }
        }
        let (Some(content), Some(base)) = (ctx.content_box(), ctx.style()) else {
            return;
        };
        let shared = Rc::clone(self.shared.as_ref().expect("bound"));
        let following_before_commands = self.following;
        self.command_scroll_seen = false;

        // element style / font changed -> new metrics, reshape everything
        if !self
            .style_key
            .as_ref()
            .is_some_and(|k| Rc::ptr_eq(k, &base))
        {
            self.style_key = Some(Rc::clone(&base));
            self.metrics = Self::metrics_for(ctx, &base);
            self.epoch += 1;
        }
        // a palette entry restyled (theme switch, ancestor state)
        for i in 0..self.palette.len() {
            let class = Arc::clone(&self.palette[i].0);
            self.run_style(ctx, &class);
        }

        let (inbox, commands) = {
            let mut s = shared.borrow_mut();
            let inbox = s.inbox.lock().unwrap_or_else(|e| e.into_inner()).take();
            (inbox, std::mem::take(&mut s.commands))
        };
        // layout first with the current cache so row counts / widths are
        // right for what follows
        self.frame.text = Rect::new(content.x, content.y, content.w, content.h);
        for c in commands {
            self.apply_command(c);
        }
        if inbox.reset {
            self.apply_command(Command::Reset);
        }
        if let Some(info) = inbox.info {
            self.apply_info(info);
        }
        for r in inbox.replies {
            self.apply_reply(r);
        }
        self.layout(ctx, content, Rc::clone(&base));
        let before = self.view_key();
        self.prefetch();
        self.clamp_bottom();
        // trimming / clamping may have moved what's visible - lay out again
        if self.view_key() != before {
            self.layout(ctx, content, base);
        }

        if std::mem::take(&mut self.copy_requested)
            && let Some(done) = self.start_copy()
        {
            self.deliver(done, ctx);
        }
        if let Some(done) = self.copy_done.take() {
            self.deliver(done, ctx);
        }

        if self.command_scroll_seen
            && self.following != following_before_commands
            && let Some(notifier) = self.follow_changed_notifier(self.following)
        {
            ctx.post(notifier);
        }

        let mut s = shared.borrow_mut();
        s.following = self.following;
        s.wrap = self.wrap;
        s.line_numbers = self.line_numbers;
        s.selection = self.selection_range();
    }

    fn paint_impl(&self, ctx: &mut BehaviorPaintCtx<'_>) {
        let f = &self.frame;
        let Some(base) = &f.base_style else { return };
        if f.content.w <= 0.0 || f.content.h <= 0.0 {
            return;
        }
        let m = self.metrics;
        let canvas = &mut *ctx.canvas;
        canvas.push_clip_rect(f.content, Corners::uniform(0.0));

        // gutter
        if f.gutter.w > 0.0 {
            let gs = f.gutter_style.as_deref().unwrap_or(base);
            if gs.background_color.a > 0 {
                canvas.fill_rect(f.gutter, gs.background_color);
            }
            let bw = gs.border_width.right;
            if bw > 0.0
                && !matches!(
                    gs.border_style.right,
                    rwg_css::properties::BorderStyle::None
                )
            {
                canvas.fill_rect(
                    Rect::new(f.gutter.right() - bw, f.gutter.y, bw, f.gutter.h),
                    gs.border_color.right,
                );
            }
            for row in &f.rows {
                if row.part != 0 {
                    continue; // continuation of a wrapped line
                }
                let Some(n) = self.cache.get(row.line).and_then(|l| l.number.as_ref()) else {
                    continue;
                };
                let x = f.gutter.right() - m.char_w - n.width;
                draw_text(
                    canvas,
                    gs,
                    &n.glyphs,
                    &n.text,
                    Point::new(x, row.y),
                    &m,
                    gs.color,
                );
            }
        }

        // text
        canvas.push_clip_rect(f.text, Corners::uniform(0.0));
        let sel = self.selection_range();
        for row in &f.rows {
            let Some(cached) = self.cache.get(row.line) else {
                continue;
            };
            let Some(segs) = cached.shaped.get(row.part) else {
                continue;
            };
            let part_text = cached
                .line
                .parts
                .get(row.part)
                .map_or("", |p| p.text.as_str());
            let visible = |seg: &&Segment| {
                let x = f.text_x + seg.col as f32 * m.char_w;
                x <= f.text.right() && x + seg.cols as f32 * m.char_w >= f.text.x
            };
            let fill_bg = |canvas: &mut dyn rwg_gfx::Canvas, seg: &Segment| {
                if seg.run.is_some() && seg.style.background_color.a > 0 {
                    let x = f.text_x + seg.col as f32 * m.char_w;
                    let w = seg.cols as f32 * m.char_w;
                    canvas.fill_rect(Rect::new(x, row.y, w, m.line_h), seg.style.background_color);
                }
            };
            let text = |canvas: &mut dyn rwg_gfx::Canvas, seg: &Segment| {
                let x = f.text_x + seg.col as f32 * m.char_w;
                draw_text(
                    canvas,
                    &seg.style,
                    &seg.glyphs,
                    part_text
                        .get(seg.range.start as usize..seg.range.end as usize)
                        .unwrap_or(""),
                    Point::new(x, row.y),
                    &m,
                    seg.style.color,
                );
            };
            match sel.as_ref().and_then(|s| self.selection_rect(s, *row)) {
                // the highlight goes over the run backgrounds, under the text
                Some(hl) => {
                    for seg in segs.iter().filter(visible) {
                        fill_bg(canvas, seg);
                    }
                    canvas.fill_rect(hl, f.selection_color);
                    for seg in segs.iter().filter(visible) {
                        text(canvas, seg);
                    }
                }
                None => {
                    for seg in segs.iter().filter(visible) {
                        fill_bg(canvas, seg);
                        text(canvas, seg);
                    }
                }
            }
        }
        canvas.pop_clip();

        // scrollbars
        for (track, thumb) in [(f.v_track, f.v_thumb), (f.h_track, f.h_thumb)] {
            let Some(tr) = track else { continue };
            if f.track_color.a > 0 {
                canvas.fill_rect(tr, f.track_color);
            }
            let th = thumb.inflate(rwg_geom::Edges {
                top: -2.0,
                right: -2.0,
                bottom: -2.0,
                left: -2.0,
            });
            let r = (th.w.min(th.h) * 0.5).max(0.0);
            canvas.fill_round_rect(th, Corners::uniform(r), f.thumb_color);
        }
        canvas.pop_clip();
    }

    /// The highlight of `sel` on one visible row, if it touches the row -
    /// plus a character's width for the line break when the selection runs
    /// on past the line's end.
    fn selection_rect(&self, sel: &LogSelection, row: RowRef) -> Option<Rect> {
        let line = &self.cache.get(row.line)?.line;
        let text = line_text(line);
        let (a, b) = slice_in(sel, line, &text)?;
        let ps: usize = line.parts[..row.part.min(line.parts.len())]
            .iter()
            .map(|p| p.text.len())
            .sum();
        let part = line.parts.get(row.part).map_or("", |p| p.text.as_str());
        let pe = ps + part.len();
        let last_part = row.part + 1 >= line.parts.len();
        let lo = a.max(ps);
        let hi = b.min(pe);
        let col = |byte: usize| part[..byte - ps].chars().count() as f32;
        let mut w = if lo < hi { col(hi) - col(lo) } else { 0.0 };
        let start = if lo < hi {
            col(lo)
        } else {
            col(pe.min(b).max(ps))
        };
        // the line break is selected too
        if last_part && b == text.len() && sel.end > LogPosition::new(line.offset, b as u32) {
            w += 1.0;
        }
        if w <= 0.0 {
            return None;
        }
        let m = self.metrics;
        Some(Rect::new(
            self.frame.text_x + start * m.char_w,
            row.y,
            w * m.char_w,
            m.line_h,
        ))
    }

    fn tooltip_impl(&self, _node: NodeId, p: Point) -> Option<TooltipHit> {
        let (row, seg, rect) = self.run_at(p)?;
        let tip = self.run_data(row, seg)?.tip.as_ref()?;
        Some(TooltipHit {
            text: tip.to_string(),
            region: rect,
        })
    }

    fn cursor_impl(&self, _node: NodeId, p: Point) -> Option<CursorIcon> {
        let Some((row, seg, _)) = self.run_at(p) else {
            // selectable text
            return self.frame.text.contains(p).then_some(CursorIcon::Text);
        };
        self.run_data(row, seg)?.action.as_ref()?;
        Some(
            seg.style
                .inh()
                .cursor
                .as_deref()
                .map(CursorIcon::from_css)
                .filter(|c| *c != CursorIcon::Default)
                .unwrap_or(CursorIcon::Pointer),
        )
    }
}

/// Draw one shaped text piece with its decorations, top-left at `at`.
fn draw_text(
    canvas: &mut dyn rwg_gfx::Canvas,
    style: &ComputedStyle,
    glyphs: &[GlyphRun],
    text: &str,
    at: Point,
    m: &Metrics,
    color: Color,
) {
    if text.is_empty() {
        return;
    }
    let lead = ((m.line_h - (m.ascent + m.descent)) * 0.5).max(0.0);
    let baseline = Point::new(at.x, at.y + lead + m.ascent);
    if glyphs.is_empty() {
        let mut run = rwg_paint::text_run(style, text, None, 0);
        run.color = color;
        run.line_height = m.line_h;
        canvas.draw_text(at, &run);
    } else {
        canvas.draw_glyphs(baseline, glyphs, color);
        for line in rwg_paint::decoration_geometry(style, glyphs, baseline) {
            canvas.draw_decoration_line(line);
        }
    }
}
