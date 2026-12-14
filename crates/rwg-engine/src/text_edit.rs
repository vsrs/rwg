//! The editing core shared by the single-line `edit` behavior and the
//! textarea (ADR-0141 section 2): the text, the caret and the selection anchor,
//! grapheme and word steps, and undo / redo as a list of replacements.
//!
//! Undo keeps what each step changed - the text it removed and the text it
//! inserted, at a byte offset - not a copy of the whole text before it, so a
//! long text costs the size of its edits, not its size times the steps.
//! Consecutive typing, or consecutive deletions, merge into one step
//! (ADR-0084); a caret move, a click or an undo ends the run.

use unicode_segmentation::UnicodeSegmentation;

/// What an edit was, for merging undo steps (ADR-0084).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKind {
    /// typed text (keys, `WM_CHAR`) - consecutive ones merge
    Typing,
    /// Backspace / Delete - consecutive ones merge
    Deleting,
    /// paste, cut, an IME commit - always a step of its own
    Other,
}

/// Bytes `a..b` of the text to become `s`, for
/// [`replace_each`](TextEditCore::replace_each).
#[cfg(feature = "textarea")]
pub(crate) type Replacement = (usize, usize, String);

/// One replacement: at byte `at`, `removed` gave way to `inserted`.
#[derive(Clone, Debug, PartialEq)]
struct Op {
    at: usize,
    removed: String,
    inserted: String,
}

/// One undo step: its replacements in order, and the selection
/// (`(anchor, caret)`) before and after it.
#[derive(Clone, Debug)]
struct Step {
    ops: Vec<Op>,
    before: (usize, usize),
    after: (usize, usize),
}

/// One change to the text, as a view keeping its own index of the text
/// sees it (the textarea's lines): bytes `at..at + removed` of the text as
/// it was became `inserted` bytes, holding line breaks at `breaks`
/// (offsets into the inserted text).
///
/// It carries everything such a view needs, so the view never reads the
/// text: by the time it takes a change, later ones (a step's other
/// replacements, ADR-0158) may have moved the text around `at`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub(crate) at: usize,
    pub(crate) removed: usize,
    pub(crate) inserted: usize,
    pub(crate) breaks: Vec<usize>,
    /// the removed and inserted lengths in UTF-16 units, as script counts
    pub(crate) removed16: usize,
    pub(crate) inserted16: usize,
    /// `at`'s column in UTF-16 units from its line's start, and the
    /// `breaks` in UTF-16 units into the inserted text
    pub(crate) col16: usize,
    pub(crate) breaks16: Vec<usize>,
}

impl Change {
    /// `text`: the text with the change made (the text before `at` is as
    /// it was).
    fn new(text: &str, at: usize, removed: &str, inserted: &str) -> Change {
        let line = text[..at].rfind('\n').map_or(0, |i| i + 1);
        let breaks: Vec<usize> = inserted.match_indices('\n').map(|(i, _)| i).collect();
        Change {
            at,
            removed: removed.len(),
            inserted: inserted.len(),
            breaks16: breaks
                .iter()
                .map(|&b| inserted[..b].encode_utf16().count())
                .collect(),
            breaks,
            removed16: removed.encode_utf16().count(),
            inserted16: inserted.encode_utf16().count(),
            col16: text[line..at].encode_utf16().count(),
        }
    }
}

/// Undo steps an editor keeps.
const UNDO_LIMIT: usize = 100;

/// The text being edited and its selection. `caret` and `anchor` are byte
/// offsets on character boundaries; `anchor == caret` is no selection.
#[derive(Default)]
pub(crate) struct TextEditCore {
    pub(crate) text: String,
    pub(crate) caret: usize,
    pub(crate) anchor: usize,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// the kind of the last step while the next may merge into it
    run: Option<EditKind>,
    /// bumped by every change to the text (ADR-0141 section 7)
    version: u64,
    /// the changes since the last [`take_changes`](Self::take_changes),
    /// kept only once [`log_changes`](Self::log_changes) asked for them
    changes: Option<Vec<Change>>,
    /// bumped by every [`reset`](Self::reset): the text was replaced whole
    resets: u64,
}

impl TextEditCore {
    /// Start over with `text`, the caret at its end, nothing to undo - a
    /// value set from outside isn't an edit.
    pub(crate) fn reset(&mut self, text: String) {
        self.text = text;
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.undo.clear();
        self.redo.clear();
        self.run = None;
        self.version += 1;
        self.resets += 1;
        if let Some(log) = &mut self.changes {
            log.clear();
        }
    }

    /// Keep a log of the changes to the text for
    /// [`take_changes`](Self::take_changes).
    #[cfg(feature = "textarea")] // its journal: the textarea's marks follow edits
    pub(crate) fn log_changes(&mut self) {
        self.changes.get_or_insert_with(Vec::new);
    }

    /// The changes since the last call, in order (empty unless logging).
    #[cfg(feature = "textarea")]
    pub(crate) fn take_changes(&mut self) -> Vec<Change> {
        self.changes
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The line index has not yet consumed the last edit.
    #[cfg(feature = "textarea")]
    pub(crate) fn has_changes(&self) -> bool {
        self.changes.as_ref().is_some_and(|log| !log.is_empty())
    }

    /// Bumped by every [`reset`](Self::reset): a view rebuilds from the
    /// whole text when it moved.
    #[cfg(feature = "textarea")]
    pub(crate) fn resets(&self) -> u64 {
        self.resets
    }

    fn logged(&mut self, at: usize, removed: &str, inserted: &str) {
        if let Some(log) = &mut self.changes {
            log.push(Change::new(&self.text, at, removed, inserted));
        }
    }

    /// The selection as an ordered byte range.
    pub(crate) fn span(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    /// Byte offset `b` as script counts it: UTF-16 units.
    pub(crate) fn utf16_at(&self, b: usize) -> usize {
        self.text[..b.min(self.text.len())].encode_utf16().count()
    }

    /// The byte offset of UTF-16 offset `u`, at a char boundary; the end
    /// past the text.
    pub(crate) fn byte_at_utf16(&self, u: usize) -> usize {
        let mut n = 0;
        for (i, c) in self.text.char_indices() {
            if n >= u {
                return i;
            }
            n += c.len_utf16();
        }
        self.text.len()
    }

    /// The selected text.
    pub(crate) fn selected(&self) -> &str {
        let (a, b) = self.span();
        &self.text[a..b]
    }

    /// Bumped by every change to the text.
    #[allow(dead_code)] // the textarea's marks read it (ADR-0141 section 7)
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Put the caret at `pos`; collapse the selection unless `extend`. Ends
    /// an undo run.
    pub(crate) fn move_caret(&mut self, pos: usize, extend: bool) {
        self.caret = pos.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
        self.run = None;
    }

    /// Select `anchor..caret` (either order). Ends an undo run.
    pub(crate) fn select(&mut self, anchor: usize, caret: usize) {
        self.anchor = anchor.min(self.text.len());
        self.caret = caret.min(self.text.len());
        self.run = None;
    }

    /// The selection moved on its own: the next step won't merge.
    pub(crate) fn break_run(&mut self) {
        self.run = None;
    }

    /// Replace `a..b` with `s`, leaving the selection at `sel`
    /// (`(anchor, caret)`), as a step of `kind`. Every change to the text
    /// goes through here.
    fn replace(&mut self, a: usize, b: usize, s: &str, kind: EditKind, sel: (usize, usize)) {
        let before = (self.anchor, self.caret);
        let op = Op {
            at: a,
            removed: self.text[a..b].to_string(),
            inserted: s.to_string(),
        };
        self.text.replace_range(a..b, s);
        self.logged(a, &op.removed, s);
        (self.anchor, self.caret) = sel;
        self.version += 1;
        self.redo.clear();
        let merges = kind != EditKind::Other && self.run == Some(kind);
        match self.undo.last_mut() {
            Some(step) if merges => {
                merge_op(&mut step.ops, op);
                step.after = sel;
            }
            _ => {
                self.undo.push(Step {
                    ops: vec![op],
                    before,
                    after: sel,
                });
                if self.undo.len() > UNDO_LIMIT {
                    self.undo.remove(0);
                }
            }
        }
        self.run = (kind != EditKind::Other).then_some(kind);
    }

    /// Replace each `(a, b, s)` of `edits` (ranges of the text as it is, in
    /// order, not overlapping) as one step, leaving the selection at `sel`.
    /// Each is a replacement of its own, so what follows the text (the
    /// textarea's marks) moves only where it changed.
    #[cfg(feature = "textarea")] // the textarea's indent / outdent
    pub(crate) fn replace_each(&mut self, edits: &[Replacement], sel: (usize, usize)) -> bool {
        if edits.is_empty() {
            return false;
        }
        let before = (self.anchor, self.caret);
        // from the last: the ranges before it stay where they were
        let mut ops = Vec::with_capacity(edits.len());
        for (a, b, s) in edits.iter().rev() {
            let removed = self.text[*a..*b].to_string();
            self.text.replace_range(*a..*b, s);
            self.logged(*a, &removed, s);
            ops.push(Op {
                at: *a,
                removed,
                inserted: s.clone(),
            });
        }
        (self.anchor, self.caret) = clamp_sel(sel, self.text.len());
        self.version += 1;
        self.redo.clear();
        self.undo.push(Step {
            ops,
            before,
            after: (self.anchor, self.caret),
        });
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.run = None;
        true
    }

    /// Replace the selection (or nothing, if collapsed) with `s`; the caret
    /// after it. Whether the text changed.
    pub(crate) fn insert(&mut self, s: &str, kind: EditKind) -> bool {
        let (a, b) = self.span();
        if a == b && s.is_empty() {
            return false;
        }
        let end = a + s.len();
        self.replace(a, b, s, kind, (end, end));
        true
    }

    /// Type `s` over the text (overwrite mode, ADR-0143): it replaces
    /// [`overwrite_span`](Self::overwrite_span); the caret after it.
    pub(crate) fn overwrite(&mut self, s: &str, kind: EditKind) -> bool {
        let (a, b) = self.overwrite_span(s);
        if a == b && s.is_empty() {
            return false;
        }
        let end = a + s.len();
        self.replace(a, b, s, kind, (end, end));
        true
    }

    /// What typing `s` in overwrite mode replaces: the selection, else as
    /// many graphemes after the caret as `s` has - never a line break,
    /// never past the end.
    pub(crate) fn overwrite_span(&self, s: &str) -> (usize, usize) {
        let (a, b) = self.span();
        if a != b {
            return (a, b);
        }
        let mut end = a;
        for _ in s.graphemes(true) {
            if end >= self.text.len() || self.text[end..].starts_with(['\n', '\r']) {
                break;
            }
            end = self.next_boundary(end);
        }
        (a, end)
    }

    /// Delete the selection, else what's between the caret and `to` (a
    /// grapheme or word step either way). Whether the text changed.
    pub(crate) fn delete_to(&mut self, to: usize, kind: EditKind) -> bool {
        let (mut a, mut b) = self.span();
        if a == b {
            a = self.caret.min(to);
            b = self.caret.max(to).min(self.text.len());
        }
        if a == b {
            return false;
        }
        self.replace(a, b, "", kind, (a, a));
        true
    }

    /// Backspace: the selection, else the grapheme before the caret.
    pub(crate) fn backspace(&mut self, kind: EditKind) -> bool {
        self.delete_to(self.prev_boundary(self.caret), kind)
    }

    /// Delete: the selection, else the grapheme after the caret.
    pub(crate) fn delete_forward(&mut self, kind: EditKind) -> bool {
        self.delete_to(self.next_boundary(self.caret), kind)
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Take back the last step; the selection as it was before it.
    pub(crate) fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        for op in step.ops.iter().rev() {
            self.text
                .replace_range(op.at..op.at + op.inserted.len(), &op.removed);
            self.logged(op.at, &op.inserted, &op.removed);
        }
        (self.anchor, self.caret) = clamp_sel(step.before, self.text.len());
        self.redo.push(step);
        self.run = None;
        self.version += 1;
        true
    }

    /// Do the last undone step again; the selection as it was after it.
    pub(crate) fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        for op in &step.ops {
            self.text
                .replace_range(op.at..op.at + op.removed.len(), &op.inserted);
            self.logged(op.at, &op.removed, &op.inserted);
        }
        (self.anchor, self.caret) = clamp_sel(step.after, self.text.len());
        self.undo.push(step);
        self.run = None;
        self.version += 1;
        true
    }

    /// Byte offset one **grapheme cluster** (UAX-29) before `i` - so
    /// arrow-left / Backspace step one *visible* character: a base and its
    /// combining marks, a ZWJ emoji sequence, a flag pair, an Indic conjunct.
    pub(crate) fn prev_boundary(&self, i: usize) -> usize {
        self.text[..i]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(j, _)| j)
    }

    /// Byte offset one grapheme cluster after `i`.
    pub(crate) fn next_boundary(&self, i: usize) -> usize {
        self.text[i..]
            .grapheme_indices(true)
            .next()
            .map_or(self.text.len(), |(_, g)| i + g.len())
    }

    /// Byte offset of the previous word start (skip spaces, then word
    /// characters).
    pub(crate) fn prev_word(&self, mut i: usize) -> usize {
        let s = self.text.as_str();
        let back = |i: usize| s[..i].char_indices().next_back();
        while let Some((j, c)) = back(i) {
            if c.is_whitespace() {
                i = j;
            } else {
                break;
            }
        }
        while let Some((j, c)) = back(i) {
            if c.is_whitespace() {
                break;
            }
            i = j;
        }
        i
    }

    /// Byte offset of the next word end (skip word characters, then spaces).
    pub(crate) fn next_word(&self, mut i: usize) -> usize {
        let s = self.text.as_str();
        let fwd = |i: usize| s[i..].chars().next().map(|c| (i + c.len_utf8(), c));
        while let Some((j, c)) = fwd(i) {
            if c.is_whitespace() {
                break;
            }
            i = j;
        }
        while let Some((j, c)) = fwd(i) {
            if !c.is_whitespace() {
                break;
            }
            i = j;
        }
        i
    }
}

fn clamp_sel((a, c): (usize, usize), len: usize) -> (usize, usize) {
    (a.min(len), c.min(len))
}

/// Add `op` to a step, joined to its last replacement when it continues it:
/// typing on at the end of what was typed (inserting, or overwriting what
/// followed), Delete eating further forward (the same `at`: nothing was
/// inserted), Backspace eating further back. Anything else is an op of its
/// own.
fn merge_op(ops: &mut Vec<Op>, op: Op) {
    if let Some(last) = ops.last_mut() {
        if op.at == last.at + last.inserted.len() {
            last.removed.push_str(&op.removed);
            last.inserted.push_str(&op.inserted);
            return;
        }
        if op.inserted.is_empty() && last.inserted.is_empty() && op.at + op.removed.len() == last.at
        {
            last.at = op.at;
            last.removed.insert_str(0, &op.removed);
            return;
        }
    }
    ops.push(op);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(text: &str) -> TextEditCore {
        let mut c = TextEditCore::default();
        c.reset(text.into());
        c
    }

    #[test]
    fn typing_and_deleting_runs_merge_into_one_step_each() {
        let mut c = core("a");
        for s in ["b", "c", "d"] {
            c.insert(s, EditKind::Typing);
        }
        c.backspace(EditKind::Deleting);
        c.backspace(EditKind::Deleting);
        assert_eq!(c.text, "ab");
        assert_eq!(c.undo.len(), 2);
        // one op each: the run is joined, not a list of keystrokes
        assert_eq!(c.undo[0].ops.len(), 1);
        assert_eq!(c.undo[1].ops.len(), 1);
        assert!(c.undo());
        assert_eq!(c.text, "abcd");
        assert!(c.undo());
        assert_eq!(c.text, "a");
        assert!(!c.undo());
        assert!(c.redo());
        assert_eq!(c.text, "abcd");
        assert_eq!(c.caret, 4);
    }

    #[test]
    fn undo_restores_the_selection_from_before_the_step() {
        let mut c = core("hello world");
        c.select(0, 5);
        c.insert("bye", EditKind::Other);
        assert_eq!(c.text, "bye world");
        assert!(c.undo());
        assert_eq!(c.text, "hello world");
        assert_eq!((c.anchor, c.caret), (0, 5));
        assert!(c.redo());
        assert_eq!((c.anchor, c.caret), (3, 3));
    }

    #[test]
    fn a_caret_move_ends_the_run_and_a_new_edit_drops_the_redo() {
        let mut c = core("");
        c.insert("ab", EditKind::Typing);
        c.move_caret(0, false);
        c.insert("x", EditKind::Typing);
        assert_eq!(c.text, "xab");
        assert_eq!(c.undo.len(), 2);
        c.undo();
        assert!(c.can_redo());
        c.insert("y", EditKind::Typing);
        assert!(!c.can_redo());
    }

    #[test]
    fn forward_deletes_merge_and_graphemes_step_whole() {
        let mut c = core("ab\u{1F468}\u{200D}\u{1F469}cd");
        c.move_caret(2, false);
        // a ZWJ sequence is one grapheme
        c.delete_forward(EditKind::Deleting);
        assert_eq!(c.text, "abcd");
        c.delete_forward(EditKind::Deleting);
        assert_eq!(c.text, "abd");
        assert_eq!(c.undo.len(), 1);
        assert_eq!(c.undo[0].ops.len(), 1);
        c.undo();
        assert_eq!(c.text, "ab\u{1F468}\u{200D}\u{1F469}cd");
    }

    #[test]
    fn empty_edits_change_nothing_and_the_undo_history_is_bounded() {
        let mut c = core("ab");
        assert!(!c.insert("", EditKind::Typing));
        assert!(!c.overwrite("", EditKind::Typing));
        assert!(!c.redo());
        assert!(c.undo.is_empty());
        for i in 0..UNDO_LIMIT + 5 {
            c.insert(&i.to_string(), EditKind::Other);
        }
        assert_eq!(c.undo.len(), UNDO_LIMIT);
        while c.undo() {}
        // the oldest steps fell off: their text stays
        assert_eq!(c.text, "ab01234");
    }

    #[test]
    fn ops_that_dont_adjoin_stay_apart() {
        let op = |at: usize, removed: &str, inserted: &str| Op {
            at,
            removed: removed.into(),
            inserted: inserted.into(),
        };
        let mut ops = vec![op(4, "x", "")];
        merge_op(&mut ops, op(4, "y", "")); // Delete again
        merge_op(&mut ops, op(3, "w", "")); // Backspace
        assert_eq!(ops.len(), 1);
        assert_eq!((ops[0].at, &*ops[0].removed), (3, "wxy"));
        merge_op(&mut ops, op(9, "z", ""));
        merge_op(&mut ops, op(0, "", "q"));
        assert_eq!(ops.len(), 3);
    }

    #[test]
    fn every_change_bumps_the_version() {
        let mut c = core("a");
        let v = c.version();
        c.insert("b", EditKind::Typing);
        c.undo();
        c.redo();
        c.move_caret(0, false);
        assert_eq!(c.version(), v + 3);
        assert!(!c.delete_to(0, EditKind::Deleting), "nothing to delete");
        assert_eq!(c.version(), v + 3);
    }

    #[cfg(feature = "textarea")]
    #[test]
    fn the_change_log_reports_edits_undos_and_redos_in_order() {
        let mut c = core("ab");
        c.insert("x", EditKind::Typing);
        assert!(c.take_changes().is_empty(), "not logging yet");
        c.log_changes();
        c.move_caret(1, false);
        c.insert("1\n2", EditKind::Other);
        c.undo();
        c.redo();
        let log = c.take_changes();
        let brief: Vec<_> = log
            .iter()
            .map(|c| {
                (
                    c.at,
                    c.removed,
                    c.inserted,
                    c.breaks.clone(),
                    c.removed16,
                    c.inserted16,
                )
            })
            .collect();
        assert_eq!(
            brief,
            [
                (1, 0, 3, vec![1], 0, 3),
                (1, 3, 0, vec![], 3, 0),
                (1, 0, 3, vec![1], 0, 3),
            ]
        );
        assert!(c.take_changes().is_empty());
        let r = c.resets();
        c.reset("new".into());
        assert_eq!(c.resets(), r + 1);
    }

    /// A step of several replacements logs each with its column and breaks
    /// as of when it was made, though the text moved on after it.
    #[cfg(feature = "textarea")]
    #[test]
    fn replace_each_logs_each_change_as_it_was_made() {
        let mut c = core("\u{e9}a\nb");
        c.log_changes();
        let edits = [(0, 0, "  ".to_string()), (4, 4, "x\n".to_string())];
        assert!(c.replace_each(&edits, (0, 0)));
        assert_eq!(c.text, "  \u{e9}a\nx\nb");
        c.undo();
        assert_eq!(c.text, "\u{e9}a\nb");
        let brief: Vec<_> = c
            .take_changes()
            .iter()
            .map(|c| (c.at, c.removed, c.inserted, c.col16, c.breaks16.clone()))
            .collect();
        // made from the last; undone from the first
        assert_eq!(
            brief,
            [
                (4, 0, 2, 0, vec![1]),
                (0, 0, 2, 0, vec![]),
                (0, 2, 0, 0, vec![]),
                (4, 2, 0, 0, vec![]),
            ]
        );
        assert!(!c.replace_each(&[], (0, 0)), "nothing to do");
    }

    #[test]
    fn overwriting_replaces_graphemes_up_to_the_line_end_in_one_step() {
        let mut c = core("ab\u{e9}\ncd");
        c.move_caret(0, false);
        // one grapheme each, a two-byte one too
        assert!(c.overwrite("x", EditKind::Typing));
        assert!(c.overwrite("y", EditKind::Typing));
        assert!(c.overwrite("z", EditKind::Typing));
        assert_eq!(c.text, "xyz\ncd");
        // at the line break: inserts
        assert!(c.overwrite("w", EditKind::Typing));
        assert_eq!(c.text, "xyzw\ncd");
        assert_eq!(c.caret, 4);
        // one undo step back to the start
        assert!(c.undo());
        assert_eq!(c.text, "ab\u{e9}\ncd");
        assert_eq!(c.caret, 0);
        assert!(!c.can_undo());
        // a selection is replaced whole; past the end it inserts
        c.select(0, 2);
        assert_eq!(c.overwrite_span("q"), (0, 2));
        c.move_caret(c.text.len(), false);
        assert!(c.overwrite("e", EditKind::Typing));
        assert_eq!(c.text, "ab\u{e9}\ncde");
    }

    #[test]
    fn words_step_over_spaces() {
        let c = core("one  two three");
        assert_eq!(c.prev_word(9), 5);
        assert_eq!(c.next_word(0), 5);
        assert_eq!(c.next_word(5), 9);
        assert_eq!(c.prev_word(0), 0);
    }
}
