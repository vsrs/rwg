//! Highlighting a `<textarea>` (ADR-0141 section 5): a host's [`Highlighter`]
//! styles one line at a time, given the state the line before it left.
//!
//! ```ignore
//! struct Comments;
//! impl Highlighter for Comments {
//!     type State = bool; // inside a /* ... */ block
//!     fn start(&self) -> bool { false }
//!     fn line(&self, text: &str, inside: &bool, out: &mut LineStyle) -> bool {
//!         // ... push `HlRun`s into `out.runs`, set `out.class` ...
//!         *inside
//!     }
//! }
//! doc.set_highlighter(textarea, Comments);
//! ```
//!
//! The runs' classes style the text through CSS (`textarea run.keyword
//! { ... }`), the line's class the whole line (`textarea line.h1 { ... }`).
//! After an edit the textarea re-highlights from the changed line and stops
//! at the first line whose end state is what it was: the text below is
//! styled as before.

use std::any::Any;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// A stretch of a line styled by `textarea run.<classes>`.
#[derive(Clone, Debug, PartialEq)]
pub struct HlRun {
    /// byte range in the line's text (on character boundaries)
    pub range: Range<usize>,
    /// one or more class names, space separated
    pub class: Arc<str>,
    /// hover tip text. `Arc<str>`, like the class, because script strings
    /// are `Value::String(Arc<str>)`: a tip from JS comes in without a
    /// copy, and cloning it into every rebuilt line style costs a
    /// refcount, not an allocation.
    pub tip: Option<Arc<str>>,
}

impl HlRun {
    pub fn new(range: Range<usize>, class: impl Into<Arc<str>>) -> HlRun {
        HlRun {
            range,
            class: class.into(),
            tip: None,
        }
    }

    pub fn with_tip(mut self, tip: impl Into<Arc<str>>) -> HlRun {
        self.tip = Some(tip.into());
        self
    }
}

/// What a highlighter says about one line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineStyle {
    /// in any order; where runs overlap, the later one's classes are added
    pub runs: Vec<HlRun>,
    /// the line's own classes (`textarea line.<class>`)
    pub class: Option<Arc<str>>,
    /// widgets in the line (ADR-0141 section 6): an empty range inserts one at
    /// that byte, a range shows one instead of that text
    pub widgets: Vec<(Range<usize>, Widget)>,
}

/// A widget shown in a textarea's text (ADR-0141 section 6): a CSS box,
/// `textarea inline.<class>`, holding `text` if any - sized by its `width`
/// / `height` or by the text, with its margins, border, padding and
/// background.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    pub class: Arc<str>,
    pub text: Option<Arc<str>>,
    /// `Arc<str>` as in [`HlRun::tip`]: shared with `Value::String`
    pub tip: Option<Arc<str>>,
    /// a real element instead of a CSS box (ADR-0140): placed in the line,
    /// it lives as long as its mark (marks only, not a highlighter's)
    pub element: Option<rwg_dom::NodeId>,
}

impl Widget {
    pub fn class(class: impl Into<Arc<str>>) -> Widget {
        Widget {
            class: class.into(),
            text: None,
            tip: None,
            element: None,
        }
    }

    /// The element `node`, placed by the textarea where the mark is.
    pub fn element(node: rwg_dom::NodeId) -> Widget {
        Widget {
            class: "".into(),
            text: None,
            tip: None,
            element: Some(node),
        }
    }

    pub fn text(mut self, text: impl Into<Arc<str>>) -> Widget {
        self.text = Some(text.into());
        self
    }

    pub fn tip(mut self, tip: impl Into<Arc<str>>) -> Widget {
        self.tip = Some(tip.into());
        self
    }
}

/// What a [`Mark`] does to its range.
#[derive(Clone, Debug, PartialEq)]
pub enum MarkKind {
    /// adds its classes to the text's `run`s
    Style,
    /// shows a widget at the range's start; takes no text
    Insert(Widget),
    /// shows a widget instead of the range's text
    Replace(Widget),
    /// A gutter control at the start of the range. See [`Mark::fold_marker`].
    FoldMarker { folded: bool },
}

/// A host's decoration of a textarea's text, kept through edits
/// (ADR-0141 section 7): set in named layers with
/// [`Document::set_marks`](crate::Document::set_marks).
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// bytes of the text as it was at the version the layer was set for
    pub range: Range<usize>,
    pub class: Option<Arc<str>>,
    /// `Arc<str>` as in [`HlRun::tip`]: shared with `Value::String`
    pub tip: Option<Arc<str>>,
    pub kind: MarkKind,
    /// whether text typed at the range's start / end joins it
    pub inclusive: (bool, bool),
}

impl Mark {
    /// Show a fold control beside the logical line containing byte `at`.
    /// Enable `textarea gutter { display: block }` and optionally style
    /// `textarea gutter expander.expanded` and `.collapsed` with CSS
    /// `content`, font, color and width. The first marker on each line wins.
    ///
    /// Activation posts `foldtoggle` with JSON detail `{at, folded}` (UTF-16
    /// position and requested state). The owner updates the marker and
    /// any [`Mark::replace`] ranges, so it can retain nested fold state.
    pub fn fold_marker(at: usize, folded: bool) -> Mark {
        Mark {
            range: at..at,
            class: None,
            tip: None,
            kind: MarkKind::FoldMarker { folded },
            inclusive: (false, false),
        }
    }

    /// Style `range` with `class` (`textarea run.<class>`).
    pub fn style(range: Range<usize>, class: impl Into<Arc<str>>) -> Mark {
        Mark {
            range,
            class: Some(class.into()),
            tip: None,
            kind: MarkKind::Style,
            inclusive: (false, false),
        }
    }

    /// Show `widget` at byte `at`.
    pub fn insert(at: usize, widget: Widget) -> Mark {
        Mark {
            range: at..at,
            class: None,
            tip: None,
            kind: MarkKind::Insert(widget),
            inclusive: (false, false),
        }
    }

    /// Show `widget` instead of `range`'s text.
    pub fn replace(range: Range<usize>, widget: Widget) -> Mark {
        Mark {
            range,
            class: None,
            tip: None,
            kind: MarkKind::Replace(widget),
            inclusive: (false, false),
        }
    }

    pub fn tip(mut self, tip: impl Into<Arc<str>>) -> Mark {
        self.tip = Some(tip.into());
        self
    }

    pub fn inclusive(mut self, start: bool, end: bool) -> Mark {
        self.inclusive = (start, end);
        self
    }
}

/// A mark layer set from Rust, for the textarea's next frame: (layer,
/// version, marks - `None` clears).
pub(crate) type MarkOp = (String, Option<u64>, Option<Vec<Mark>>);

/// Where position `p` goes when bytes `at..at + removed` become `inserted`
/// bytes (any units, as long as all four agree). `after`: a position at an
/// insertion point moves past the inserted text; one inside the removed
/// text goes to the replacement's end instead of its start.
pub(crate) fn map_pos(p: usize, at: usize, removed: usize, inserted: usize, after: bool) -> usize {
    if p < at || (p == at && !after) {
        p
    } else if p > at + removed || (p == at + removed && removed > 0) {
        p + inserted - removed
    } else if after {
        at + inserted
    } else {
        at
    }
}

/// A textarea highlighter (ADR-0141 section 5). `State` carries what spans lines -
/// an open comment, a string, a code fence - from one line's end to the
/// next line's start; `()` for a highlighter without such constructs.
pub trait Highlighter: 'static {
    type State: Clone + PartialEq + 'static;
    /// The state before the first line.
    fn start(&self) -> Self::State;
    /// Style `text` (one line, without its break) starting in `state`;
    /// return the state at its end.
    fn line(&self, text: &str, state: &Self::State, out: &mut LineStyle) -> Self::State;
}

/// A highlighter state, whatever its type: compared to stop re-highlighting
/// where the text below is unaffected.
#[derive(Clone)]
pub(crate) enum HlState {
    Rust(Rc<dyn DynState>),
    /// a script highlighter's state, as JSON
    #[cfg(feature = "script")]
    Script(Rc<str>),
}

impl PartialEq for HlState {
    fn eq(&self, other: &HlState) -> bool {
        match (self, other) {
            (HlState::Rust(a), HlState::Rust(b)) => a.eq_dyn(&**b),
            #[cfg(feature = "script")]
            (HlState::Script(a), HlState::Script(b)) => a == b,
            #[cfg(feature = "script")]
            _ => false,
        }
    }
}

pub(crate) trait DynState {
    fn as_any(&self) -> &dyn Any;
    fn eq_dyn(&self, other: &dyn DynState) -> bool;
}

impl<T: PartialEq + 'static> DynState for T {
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn eq_dyn(&self, other: &dyn DynState) -> bool {
        other.as_any().downcast_ref::<T>() == Some(self)
    }
}

/// [`Highlighter`] with its state type erased.
pub(crate) trait DynHighlighter {
    fn start(&self) -> HlState;
    fn line(&self, text: &str, state: &HlState, out: &mut LineStyle) -> HlState;
}

impl<H: Highlighter> DynHighlighter for H {
    fn start(&self) -> HlState {
        HlState::Rust(Rc::new(Highlighter::start(self)))
    }
    fn line(&self, text: &str, state: &HlState, out: &mut LineStyle) -> HlState {
        let fresh;
        let s = match state {
            HlState::Rust(s) => match s.as_any().downcast_ref::<H::State>() {
                Some(s) => s,
                None => {
                    fresh = Highlighter::start(self);
                    &fresh
                }
            },
            #[cfg(feature = "script")]
            HlState::Script(_) => {
                fresh = Highlighter::start(self);
                &fresh
            }
        };
        HlState::Rust(Rc::new(Highlighter::line(self, text, s, out)))
    }
}

/// A script highlighter's batch, waiting for the pump to run it (the
/// script can't be called from inside a frame).
#[cfg(feature = "script")]
pub(crate) struct ScriptBatch {
    pub(crate) node: rwg_dom::NodeId,
    /// the highlighting generation it was asked for
    pub(crate) generation: u64,
    pub(crate) first_line: usize,
    pub(crate) state: Rc<str>,
    pub(crate) texts: Vec<String>,
}

/// A script batch's answer: per line, its style and end state.
#[cfg(feature = "script")]
pub(crate) struct ScriptAnswer {
    pub(crate) generation: u64,
    pub(crate) first_line: usize,
    pub(crate) lines: Vec<(LineStyle, Rc<str>)>,
}

/// A script batch's result (`__rwgHighlight`'s array: per line `[runs,
/// lineClass, stateJson]`, a run `[from, to, classes, tip?]` in UTF-16
/// units) as line styles, offsets turned into bytes of `texts`.
#[cfg(feature = "script")]
pub(crate) fn script_lines(v: &rwg_value::Value, texts: &[String]) -> Vec<(LineStyle, Rc<str>)> {
    use rwg_value::Value;
    let Value::Array(lines) = v else {
        return Vec::new();
    };
    let s = |v: Option<&Value>| match v {
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    lines
        .iter()
        .zip(texts)
        .map(|(l, text)| {
            let Value::Array(parts) = l else {
                return (LineStyle::default(), Rc::from("null"));
            };
            let mut style = LineStyle {
                class: s(parts.get(1)),
                ..LineStyle::default()
            };
            if let Some(Value::Array(runs)) = parts.first() {
                for r in runs {
                    let Value::Array(r) = r else { continue };
                    let n = |i: usize| {
                        r.get(i)
                            .and_then(Value::as_f64)
                            .map(|f| f.max(0.0) as usize)
                    };
                    let (Some(a), Some(b), Some(class)) = (n(0), n(1), s(r.get(2))) else {
                        continue;
                    };
                    let (a, b) = (byte_of_utf16(text, a), byte_of_utf16(text, b));
                    if a < b {
                        style.runs.push(HlRun {
                            range: a..b,
                            class,
                            tip: s(r.get(3)),
                        });
                    }
                }
            }
            if let Some(Value::Array(ws)) = parts.get(3) {
                for w in ws {
                    let Value::Array(w) = w else { continue };
                    let n = |i: usize| {
                        w.get(i)
                            .and_then(Value::as_f64)
                            .map(|f| f.max(0.0) as usize)
                    };
                    let (Some(a), Some(b), Some(class)) = (n(0), n(1), s(w.get(2))) else {
                        continue;
                    };
                    let (a, b) = (byte_of_utf16(text, a), byte_of_utf16(text, b));
                    style.widgets.push((
                        a..b.max(a),
                        Widget {
                            class,
                            text: s(w.get(3)),
                            tip: None,
                            element: None,
                        },
                    ));
                }
            }
            let state = s(parts.get(2)).map_or_else(|| Rc::from("null"), |s| Rc::from(&*s));
            (style, state)
        })
        .collect()
}

/// The byte offset in `text` of UTF-16 offset `u` (clamped).
pub(crate) fn byte_of_utf16(text: &str, u: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= u {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_follow_insertions_and_deletions() {
        // insert 3 at 5
        assert_eq!(map_pos(4, 5, 0, 3, false), 4);
        assert_eq!(map_pos(5, 5, 0, 3, false), 5);
        assert_eq!(map_pos(5, 5, 0, 3, true), 8);
        assert_eq!(map_pos(6, 5, 0, 3, false), 9);
        // delete 5..8
        assert_eq!(map_pos(6, 5, 3, 0, false), 5);
        assert_eq!(map_pos(6, 5, 3, 0, true), 5);
        assert_eq!(map_pos(8, 5, 3, 0, false), 5);
        assert_eq!(map_pos(9, 5, 3, 0, false), 6);
        // replace 5..8 by 1
        assert_eq!(map_pos(7, 5, 3, 1, true), 6);
        assert_eq!(map_pos(8, 5, 3, 1, false), 6);
    }

    struct Depth;
    impl Highlighter for Depth {
        type State = u32;
        fn start(&self) -> u32 {
            0
        }
        fn line(&self, text: &str, d: &u32, out: &mut LineStyle) -> u32 {
            out.class = Some(format!("d{d}").into());
            d + text.matches('{').count() as u32 - text.matches('}').count() as u32
        }
    }

    #[test]
    fn erased_states_compare_by_value_and_type() {
        let h: &dyn DynHighlighter = &Depth;
        let s0 = h.start();
        let mut out = LineStyle::default();
        let s1 = h.line("fn x() {", &s0, &mut out);
        assert_eq!(out.class.as_deref(), Some("d0"));
        let s2 = h.line("}", &s1, &mut LineStyle::default());
        assert!(s2 == s0);
        assert!(s1 != s0);
        assert!(HlState::Rust(Rc::new(0u32)) != HlState::Rust(Rc::new(0u64)));
        #[cfg(feature = "script")]
        assert!(HlState::Script("null".into()) == HlState::Script("null".into()));
        #[cfg(feature = "script")]
        assert!(HlState::Rust(Rc::new(0u32)) != HlState::Script("null".into()));
    }

    /// A state of another highlighter (or a script's) restarts this one.
    #[test]
    fn a_foreign_state_starts_the_highlighter_afresh() {
        let h: &dyn DynHighlighter = &Depth;
        let check = |foreign| {
            let mut out = LineStyle::default();
            let next = h.line("{", &foreign, &mut out);
            assert_eq!(out.class.as_deref(), Some("d0"));
            assert!(next == HlState::Rust(Rc::new(1u32)));
        };
        check(HlState::Rust(Rc::new("x")));
        #[cfg(feature = "script")]
        check(HlState::Script("3".into()));
    }

    /// A script highlighter's malformed output is skipped piece by piece.
    #[test]
    #[cfg(feature = "script")]
    fn malformed_script_lines_are_skipped() {
        use rwg_value::Value;
        let num = Value::Float;
        let st = |s: &str| Value::String(s.into());
        let arr = Value::Array;
        let texts = ["héllo".to_string(), "x".to_string(), "abc".to_string()];
        assert!(script_lines(&Value::Null, &texts).is_empty());
        let v = arr(vec![
            arr(vec![
                arr(vec![
                    Value::Null,                               // not a run
                    arr(vec![num(0.0), st("no class")]),       // incomplete
                    arr(vec![num(3.0), num(1.0), st("back")]), // empty
                    arr(vec![num(1.0), num(2.0), st("e"), st("tip")]),
                ]),
                st("line"),
                st("s1"),
                arr(vec![
                    Value::Null,
                    arr(vec![num(0.0)]),
                    arr(vec![num(5.0), num(5.0), st("w"), st("…")]),
                ]),
            ]),
            Value::Null, // not a line
            arr(vec![]),
        ]);
        let lines = script_lines(&v, &texts);
        assert_eq!(lines.len(), 3);
        let (l, state) = &lines[0];
        assert_eq!(l.class.as_deref(), Some("line"));
        assert_eq!(&**state, "s1");
        assert_eq!(l.runs.len(), 1);
        assert_eq!(l.runs[0].range, 1..3, "UTF-16 offsets turned into bytes");
        assert_eq!(l.runs[0].tip.as_deref(), Some("tip"));
        assert_eq!(l.widgets.len(), 1);
        assert_eq!(l.widgets[0].0, 6..6);
        assert_eq!(l.widgets[0].1.text.as_deref(), Some("…"));
        for (l, state) in &lines[1..] {
            assert!(l.class.is_none() && l.runs.is_empty() && l.widgets.is_empty());
            assert_eq!(&**state, "null");
        }
    }
}
