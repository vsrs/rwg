//! Longhand property model, declaration parsing (incl. shorthand expansion),
//! and the [`ComputedStyle`] target.
//!
//! v1 keeps a **typed** field for every property that layout (`taffy`) or paint
//! needs right now, and a `raw` string bag for properties that later modules
//! (`rwg-paint` gradients/shadows, transforms, transitions) will parse
//! themselves. Custom properties (`--x`) live in `custom`. `font-family` /
//! `cursor` are [`byteyarn::Yarn`] - the UA default is a zero-alloc
//! `from_static`, short author values stay inline (ADR-0027).
//!
//! Three methods on [`ComputedStyle`] serve the engine's incremental paths:
//!
//! * [`ComputedStyle::diff_kind`] classifies a change between two computed
//!   styles as `Layout` (a field `rwg-layout` / text measurement reads) or
//!   `Paint` (colour, opacity, radius, `text-align`, the raw bag) - folded
//!   into two buckets. `pump` uses it to skip relayout for paint-only changes
//!   (ADR-0025).
//! * `layout_fields_differ` is the `Layout` half of that (private).
//! * [`ComputedStyle::fingerprint`] is the bucket key for the engine's `Rc`
//!   intern pool (ADR-0027).

use byteyarn::Yarn;
use rwg_value::names::ident;
use smallvec::SmallVec;

use crate::tokenizer::{Token, tokenize};
use crate::values::{LengthValue, ValueParser};
use rwg_value::Color;

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    None,
    Block,
    Inline,
    InlineBlock,
    Flex,
    InlineFlex,
    Grid,
    InlineGrid,
    Contents,
    #[cfg(feature = "table")]
    Table,
    #[cfg(feature = "table")]
    InlineTable,
    #[cfg(feature = "table")]
    TableRowGroup,
    #[cfg(feature = "table")]
    TableHeaderGroup,
    #[cfg(feature = "table")]
    TableFooterGroup,
    #[cfg(feature = "table")]
    TableRow,
    #[cfg(feature = "table")]
    TableCell,
    #[cfg(feature = "table")]
    TableColumnGroup,
    #[cfg(feature = "table")]
    TableColumn,
    #[cfg(feature = "table")]
    TableCaption,
}

#[cfg(feature = "table")]
impl Display {
    /// Whether this display establishes native table geometry.
    pub fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::InlineTable)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Position {
    Static,
    Relative,
    Absolute,
    Fixed,
    Sticky,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

/// `container-type` (ADR-0054, container queries). Establishes this element
/// as a query container for its descendants' `@container` rules and
/// `cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax` length units. Not inherited.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ContainerType {
    /// Not a query container (CSS initial value).
    #[default]
    Normal,
    /// Single-axis containment on the inline (width) axis - by far the
    /// common case (responsive component width breakpoints) and the only
    /// one this engine can resolve in a single layout pass, since a block's
    /// width is already known top-down before its children are laid out.
    InlineSize,
    /// Both axes. The block (height) axis is only queryable when this
    /// element's own height is already definite by the time its children
    /// are laid out (e.g. an explicit `height`, not `auto`) - an `auto`
    /// height here just leaves the block-size query info unavailable for
    /// that pass, per the "no eligible container" fallback.
    Size,
}

/// `app-region` (ADR-0058, custom title bars) - marks an element as a
/// window-drag surface or a caption-button role for `Document::hit_test_chrome`
/// / the pending-chrome-command click watcher. Not inherited (CSS initial
/// value `none`): a `<button>` sitting on a `drag` background is, at its own
/// pixels, the actual hit-test target already (ordinary hit-testing, not an
/// ancestor scan), so it reads its *own* `none` and "punches a hole" for
/// free - no inheritance needed for that to work.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AppRegion {
    /// Ordinary content (CSS initial value).
    #[default]
    None,
    /// A window-drag surface - the *only* value that gets a real
    /// non-client hit-test code (`HTCAPTION`): Aero Snap, double-click to
    /// maximize, and right-click for the system menu all come free from
    /// `DefWindowProc`'s own handling of it, so dragging is never
    /// hand-rolled via `SetWindowPos`.
    Drag,
    /// This element minimizes the window on click. Deliberately *not* a
    /// non-client code (would stop it receiving ordinary click messages at
    /// all) - an ordinary `HTCLIENT` element, picked up by a passive
    /// window-level click watcher instead.
    Minimize,
    /// This element maximizes/restores the window on click. Same
    /// `HTCLIENT`-not-`HTMAXBUTTON` trade-off as `Minimize` - v1 gap:
    /// no Snap Layouts hover flyout for a custom-drawn maximize element.
    Maximize,
    /// This element closes the window on click - posts `WM_CLOSE` to the
    /// real `HWND` (never a shortcut that skips the close-veto hook).
    Close,
}

/// `scrollbar-gutter` (ADR-0088): when a scroll container's vertical
/// scrollbar takes room. The standard `auto` / `stable [both-edges]`, plus
/// rwg's `predict` and `overlay`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarGutter {
    /// room only while the content overflows (the classic behaviour)
    #[default]
    Auto,
    /// room always, whether or not it overflows - no reflow when it starts
    /// to
    Stable,
    /// `stable both-edges`: the same room on the other side too (one flat
    /// enum keeps `ComputedStyle` from growing)
    StableBothEdges,
    /// rwg: like `auto`, but a first layout starts as if it overflowed and
    /// checks - one solve instead of two when the guess is right
    Predict,
    /// rwg: never any room; the bar is drawn over the content
    Overlay,
}

/// `overflow-wrap` / `word-wrap` (ADR-0147): whether a word too long for
/// its line may be cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverflowWrap {
    #[default]
    Normal,
    /// cut a word only when it fits no line; min-content keeps words
    BreakWord,
    /// the same, and min-content may cut words too
    Anywhere,
}

/// `font-size`'s initial value (`medium`), px - also what `rem` means
/// for the root element itself (ADR-0159).
pub const INITIAL_FONT_SIZE: f32 = 16.0;

/// `tab-size` (ADR-0148): tab stops every so many spaces, or every so
/// many px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabSize {
    Spaces(f32),
    Px(f32),
}

/// `list-style-type` (ADR-0172): a list item's marker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListStyleType {
    #[default]
    Disc,
    Circle,
    Square,
    Decimal,
    DecimalLeadingZero,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
    /// a `<details>`' summary, open / closed (ADR-0264): a triangle
    /// pointing down / to the end of the line
    DisclosureOpen,
    DisclosureClosed,
    None,
}

impl ListStyleType {
    pub fn from_keyword(k: &str) -> Option<Self> {
        Some(match k {
            "disc" => Self::Disc,
            "circle" => Self::Circle,
            "square" => Self::Square,
            "decimal" => Self::Decimal,
            "decimal-leading-zero" => Self::DecimalLeadingZero,
            "lower-alpha" | "lower-latin" => Self::LowerAlpha,
            "upper-alpha" | "upper-latin" => Self::UpperAlpha,
            "lower-roman" => Self::LowerRoman,
            "upper-roman" => Self::UpperRoman,
            "disclosure-open" => Self::DisclosureOpen,
            "disclosure-closed" => Self::DisclosureClosed,
            ident::NONE => Self::None,
            _ => return None,
        })
    }
}

/// `list-style-position` (ADR-0175): where a list item's marker sits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListStylePosition {
    /// in the list's indent, left of the item
    #[default]
    Outside,
    /// at the start of the item's first line, the text after it
    Inside,
}

impl ListStylePosition {
    pub fn from_keyword(k: &str) -> Option<Self> {
        match k {
            "outside" => Some(Self::Outside),
            "inside" => Some(Self::Inside),
            _ => None,
        }
    }
}

/// `interactivity` (CSS Basic UI 4, ADR-0185): `inert` takes the element
/// and what inherits it out of focus, Tab and the pointer - what the
/// `inert` attribute and a modal `<dialog>` do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Interactivity {
    #[default]
    Auto,
    Inert,
}

impl Interactivity {
    pub fn from_keyword(k: &str) -> Option<Self> {
        match k {
            "auto" => Some(Self::Auto),
            ident::INERT => Some(Self::Inert),
            _ => None,
        }
    }
}

/// rwg extension: `tab-key` (ADR-0158): what Tab does in a `<textarea>`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabKey {
    /// moves focus, as in browsers
    #[default]
    Focus,
    /// as in a code editor: Tab inserts a tab or indents the selected
    /// lines, Shift+Tab outdents them; Ctrl+Tab is left to the page
    Insert,
    /// as `insert`, with spaces: Tab fills up to the next tab stop, an
    /// indent is `tab-size` spaces
    Spaces,
}

/// `word-break` (ADR-0147).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WordBreak {
    #[default]
    Normal,
    /// a line fills to its end, cutting the word there
    BreakAll,
    /// words aren't cut (rwg doesn't break inside words anyway)
    KeepAll,
    /// the legacy value: `normal` with `overflow-wrap: anywhere`
    BreakWord,
}

/// `caret-shape` (CSS UI 4, ADR-0143): how a text field draws its caret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretShape {
    /// a bar, or a block while the field overwrites (`:overwrite`)
    #[default]
    Auto,
    Bar,
    /// over the next character
    Block,
    /// under the next character
    Underscore,
}

/// `caret-animation` (CSS UI 4, ADR-0144): whether the caret blinks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretAnimation {
    /// it blinks, every `caret-blink-time`
    #[default]
    Auto,
    /// it doesn't: it stays on, for the author to animate if they like
    Manual,
}

/// `text-transform` (ADR-0122): applied to text before it's shaped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextTransform {
    #[default]
    None,
    Uppercase,
    Lowercase,
    /// the first letter of each word
    Capitalize,
}

impl TextTransform {
    /// `text` as this transform shows it. Borrowed when there's nothing to
    /// change. `Capitalize` starts a word after whitespace or at the start
    /// of the text it's given (a text node).
    pub fn apply<'a>(self, text: &'a str) -> std::borrow::Cow<'a, str> {
        use std::borrow::Cow;
        match self {
            TextTransform::None => Cow::Borrowed(text),
            TextTransform::Uppercase => Cow::Owned(text.to_uppercase()),
            TextTransform::Lowercase => Cow::Owned(text.to_lowercase()),
            TextTransform::Capitalize => {
                let mut out = String::with_capacity(text.len());
                let mut word_start = true;
                for c in text.chars() {
                    if word_start && c.is_alphanumeric() {
                        out.extend(c.to_uppercase());
                        word_start = false;
                    } else {
                        out.push(c);
                        if c.is_whitespace() {
                            word_start = true;
                        } else if c.is_alphanumeric() {
                            word_start = false;
                        }
                    }
                }
                Cow::Owned(out)
            }
        }
    }
}

/// How clipped text ends on a single line. Local to the containing block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextOverflow {
    #[default]
    Clip,
    Ellipsis,
}

/// When a vertical thumb drag updates the scroll offset (ADR-0340).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarDrag {
    /// Move the content with the thumb.
    #[default]
    Live,
    /// On large virtual tables and trees, seek on pause or release.
    Deferred,
}

/// rwg's `scrollbar-reveal` (ADR-0105): when an overlay scrollbar
/// (`scrollbar-gutter: overlay`, `overflow: scroll-indicator`, the page's
/// with no gutter) shows. Every mode shows it on a scroll and keeps it
/// while the pointer is on it or drags it; a reserved bar always shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollbarReveal {
    /// also when the pointer comes onto the bar's strip
    #[default]
    Edge,
    /// also when the pointer moves anywhere over the scroller
    Hover,
    /// only on a scroll
    Scroll,
    /// always shown, never fades
    Always,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Overflow {
    Visible,
    Hidden,
    /// clip; no scrollbar; not scrollable (`overflow: none` folds here too)
    Clip,
    /// scrollbar always present, reserves gutter space
    Scroll,
    /// scrollbar shown (and reserves gutter) only when content overflows
    Auto,
    /// `hidden-scroll`: clip + wheel/programmatic scroll, no bar, no gutter
    HiddenScroll,
    /// `scroll-indicator`: thin translucent overlay bar, no gutter
    ScrollIndicator,
}

impl Overflow {
    /// Does this axis clip / establish a scroll frame at all?
    pub fn is_scroll_frame(self) -> bool {
        !matches!(self, Overflow::Visible)
    }
    /// Is content scrollable when it overflows on this axis?
    pub fn is_scrollable(self) -> bool {
        matches!(
            self,
            Overflow::Scroll | Overflow::Auto | Overflow::HiddenScroll | Overflow::ScrollIndicator
        )
    }
    /// Does a visible scrollbar reserve layout space (gutter)?
    pub fn reserves_gutter(self) -> bool {
        matches!(self, Overflow::Scroll | Overflow::Auto)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

/// One `grid-template-columns` / `grid-template-rows` track. `repeat(N, ...)` is
/// expanded to N entries at parse time; `minmax()` / `fit-content()` / named
/// lines / `auto-fill` are not modelled (they parse to `Auto`).
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg(feature = "grid")]
pub enum TrackSize {
    Auto,
    /// a fixed `<length>` or `<percentage>`
    Len(LengthValue),
    /// `<number>fr`
    Fr(f32),
    MinContent,
    MaxContent,
}

/// `grid-auto-flow`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg(feature = "grid")]
pub enum GridAutoFlow {
    #[default]
    Row,
    Column,
    RowDense,
    ColumnDense,
}

/// One end of a `grid-column` / `grid-row` placement. Named lines are not
/// modelled.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg(feature = "grid")]
pub enum GridPlacement {
    #[default]
    Auto,
    /// explicit 1-based line index (negative counts from the end)
    Line(i16),
    /// `span <n>`
    Span(u16),
}

/// `grid-column` / `grid-row` (start `/` end).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg(feature = "grid")]
pub struct GridLine {
    pub start: GridPlacement,
    pub end: GridPlacement,
}

/// The grid-specific longhands, split off [`ComputedStyle`] behind a `Box` so
/// the (rare) grid container pays one allocation and every other element keeps
/// its computed style small (it is cloned per-element every restyle).
#[derive(Clone, PartialEq, Debug, Default)]
#[cfg(feature = "grid")]
pub struct GridStyle {
    pub template_columns: Vec<TrackSize>,
    pub template_rows: Vec<TrackSize>,
    pub auto_flow: GridAutoFlow,
    pub column: GridLine,
    pub row: GridLine,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlignKind {
    Auto,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Baseline,
    Stretch,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BorderStyle {
    None,
    Hidden,
    Solid,
    Dashed,
    Dotted,
    Double,
    Groove,
    Ridge,
    Inset,
    Outset,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility {
    Visible,
    Hidden,
    Collapse,
}

/// `pointer-events` (inherited). Only `none` changes anything: the element
/// is never a hit-test target, but a descendant that sets `auto` again
/// still is. The SVG keywords (`visiblePainted`, `all`, ...) fold to `Auto`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PointerEvents {
    Auto,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WhiteSpace {
    Normal,
    Nowrap,
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TextAlign {
    Start,
    End,
    Left,
    Right,
    Center,
    Justify,
}

/// `direction` (ADR-0202): which way inline content runs - text, the
/// inline axis of flex and grid, `start` / `end`, the logical box sides.
/// Inherited. Parsed only with the `rtl` feature; without it every style
/// stays [`Direction::Ltr`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    #[default]
    Ltr,
    Rtl,
}

impl Direction {
    pub fn is_rtl(self) -> bool {
        self == Direction::Rtl
    }
}

/// `unicode-bidi` (ADR-0202): how an element takes part in its paragraph's
/// bidi ordering. Not inherited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum UnicodeBidi {
    #[default]
    Normal,
    Embed,
    Isolate,
    BidiOverride,
    IsolateOverride,
    Plaintext,
}

/// The inline-axis edge a logical property names (`margin-inline-start`,
/// ...): its physical side follows the element's [`Direction`] (ADR-0202).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineEdge {
    Start,
    End,
}

impl InlineEdge {
    /// The physical side this edge is under `dir`.
    pub fn side(self, dir: Direction) -> Side {
        match (self, dir) {
            (InlineEdge::Start, Direction::Ltr) | (InlineEdge::End, Direction::Rtl) => Side::Left,
            _ => Side::Right,
        }
    }
}

/// Logical margins of a scroll frame's bar within its reserved gutter.
///
/// `ends` = `None` (`scrollbar-margin: auto ...`, the default) means
/// **`max(border-radius, outer)`**: on a rounded container the bar's ends clear
/// the corner arcs; on a square one it falls back to the same small gap it has
/// from the border. `ends = Some(x)` pins an explicit end gap (`0` = full
/// length, like the Windows system scrollbar).
///
/// `inner` (toward content) / `outer` (toward the container border) are
/// **logical**. Today they map to physical left/right assuming LTR. RTL (bar on
/// the left, `inner`/`outer` swapped) is not implemented - see
/// `docs/adrs/ADR-0024.md`.
///
/// Default: `inner` 0 (the content's own margin/padding is the only separation),
/// `outer` 2 (a small breathing gap from the container's border), `ends` auto.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ScrollbarMargin {
    /// gap at both ends of the bar (block axis for a vertical bar);
    /// `None` = `max(border-radius, outer)`
    pub ends: Option<f32>,
    /// gap between the bar and the content edge
    pub inner: f32,
    /// gap between the bar and the container's inner border edge
    pub outer: f32,
}

impl ScrollbarMargin {
    pub const DEFAULT: ScrollbarMargin = ScrollbarMargin {
        ends: None,
        inner: 0.0,
        outer: 2.0,
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FontStyle {
    Normal,
    Italic,
    Oblique,
}

/// `line-height`: `normal` -> factor 1.2 applied by text layout; number is a
/// multiple of font-size; length is absolute px (already resolved lazily).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LineHeight {
    Normal,
    Number(f32),
    Length(LengthValue),
}

/// `vertical-align` of an inline-level box within its line box. Not inherited.
/// `Length` is px above the baseline (negative = below); `Percent` is a fraction
/// of the line height above the baseline. `TextTop` / `TextBottom` are treated
/// as `Top` / `Bottom` until real per-run parent metrics land (`rwg-layout`).
/// `CapMiddle` (`cap-middle`, rwg's own, ADR-0269) centres the box on the
/// middle of the capitals, where a checkbox sits by its caption (ADR-0193).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum VerticalAlign {
    Baseline,
    Sub,
    Super,
    TextTop,
    TextBottom,
    Middle,
    CapMiddle,
    Top,
    Bottom,
    Length(f32),
    Percent(f32),
}

// ---------------------------------------------------------------------------
// Per-side helpers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SideLengths {
    pub top: LengthValue,
    pub right: LengthValue,
    pub bottom: LengthValue,
    pub left: LengthValue,
}

impl SideLengths {
    pub const ZERO: SideLengths = SideLengths {
        top: LengthValue::Dip(0.0),
        right: LengthValue::Dip(0.0),
        bottom: LengthValue::Dip(0.0),
        left: LengthValue::Dip(0.0),
    };
    pub const AUTO: SideLengths = SideLengths {
        top: LengthValue::Auto,
        right: LengthValue::Auto,
        bottom: LengthValue::Auto,
        left: LengthValue::Auto,
    };
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SideColors {
    pub top: Color,
    pub right: Color,
    pub bottom: Color,
    pub left: Color,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SideStyles {
    pub top: BorderStyle,
    pub right: BorderStyle,
    pub bottom: BorderStyle,
    pub left: BorderStyle,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SideWidths {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

/// Which of an element's colours are `currentcolor` (ADR-0116): bits of
/// [`ComputedStyle::current_color`]. The cascade, and each animation frame,
/// copy the element's `color` into them.
pub mod current_color {
    pub const BORDER_TOP: u8 = 1;
    pub const BORDER_RIGHT: u8 = 2;
    pub const BORDER_BOTTOM: u8 = 4;
    pub const BORDER_LEFT: u8 = 8;
    pub const BORDERS: u8 = 15;
    pub const OUTLINE: u8 = 16;
    pub const BACKGROUND: u8 = 32;
    /// `color: currentcolor` - the parent's colour, resolved once by the
    /// cascade
    pub const TEXT: u8 = 64;

    /// The border bit for `side`.
    pub fn border(side: super::Side) -> u8 {
        match side {
            super::Side::Top => BORDER_TOP,
            super::Side::Right => BORDER_RIGHT,
            super::Side::Bottom => BORDER_BOTTOM,
            super::Side::Left => BORDER_LEFT,
        }
    }
}

/// The four corner radii (circles: one radius per corner) - their px
/// parts; a percentage part lives in [`RareStyle::border_radius_pct`]
/// (ADR-0115). [`ComputedStyle::corner_radii`] resolves both for a box.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct CornerRadii {
    pub tl: f32,
    pub tr: f32,
    pub br: f32,
    pub bl: f32,
}

// ---------------------------------------------------------------------------
// ComputedStyle
// ---------------------------------------------------------------------------

/// How much of the frame pipeline a style change forces to re-run. A visual
/// vs. dimension/model split, folded into just `Layout` for the latter two
/// since layout has no incremental path yet.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum ChangeKind {
    /// only the box's pixels changed - repaint, no restyle/relayout of others
    Paint,
    /// geometry may have changed - relayout (and repaint)
    Layout,
}

/// The resolved style of one element. Inheritable properties are copied from the
/// parent before cascading; non-inherited reset to their initial value.
#[derive(Clone, Debug, PartialEq)]
pub struct ComputedStyle {
    /// Computed native caption formatting; absent on ordinary elements.
    #[cfg(feature = "tree")]
    pub tree: Option<std::rc::Rc<TreeFormatting>>,
    // box
    pub display: Display,
    /// `display: list-item` (ADR-0172): laid out as `block`, with a marker.
    /// Here, not in the rare block: every `<li>` sets it, and a rare block
    /// of its own per item would cost an allocation each.
    pub list_item: bool,
    pub position: Position,
    pub box_sizing: BoxSizing,
    pub inset: SideLengths,
    pub width: LengthValue,
    pub height: LengthValue,
    pub min_width: LengthValue,
    pub min_height: LengthValue,
    pub max_width: LengthValue,
    pub max_height: LengthValue,
    pub margin: SideLengths,
    pub padding: SideLengths,
    pub border_width: SideWidths,
    pub border_style: SideStyles,
    pub border_color: SideColors,
    pub border_radius: CornerRadii,
    /// [`current_color`] bits: the colours that follow `color`. Initially
    /// the borders and the outline, as in CSS.
    pub current_color: u8,
    /// Some corner of `border-radius` has a percentage part
    /// ([`RareStyle::border_radius_pct`] isn't all zero). Kept here, in
    /// padding the struct already had, so painting a box without one - nearly
    /// every box - never reads the rare block for its corners (ADR-0115).
    /// Set together with the percentages, by the cascade and by animations.
    pub radius_pct: bool,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,

    // flex
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: LengthValue,
    pub justify_content: AlignKind,
    pub align_items: AlignKind,
    pub align_self: AlignKind,
    pub align_content: AlignKind,
    pub row_gap: LengthValue,
    pub column_gap: LengthValue,
    pub order: i32,

    // text / font (inherited)
    pub color: Color,
    /// `Yarn`: the UA default is a zero-alloc `from_static`; short author stacks
    /// (`system-ui`) stay inline; only long stacks touch the heap.
    pub font_family: Yarn,
    pub font_size: f32, // resolved px
    pub font_weight: u16,
    pub font_style: FontStyle,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub white_space: WhiteSpace,
    /// `direction` (ADR-0202), inherited
    pub direction: Direction,

    // paint
    pub background_color: Color,
    pub opacity: f32,
    pub visibility: Visibility,
    pub pointer_events: PointerEvents,

    /// The non-inherited properties most elements leave at their initial
    /// value - outline, container, `z-index`, `behavior`, grid, ... - behind
    /// one pointer (ADR-0092). Read with [`rare`](Self::rare), write with
    /// [`rare_mut`](Self::rare_mut). Inheriting starts it over (`None`).
    pub rare: Rare<RareStyle>,
    /// The inherited ones (`letter-spacing`, `cursor`, scrollbar colour /
    /// width, ...): inheriting copies the pointer, as for `custom`
    /// (ADR-0092). [`inh`](Self::inh) / [`inh_mut`](Self::inh_mut).
    pub rare_inherited: Rare<RareInherited>,
    /// Custom properties (`--x`) - inherited, as CSS defines them.
    pub custom: CustomProps,
    /// What this style's [`LengthValue::Expr`]s point at (ADR-0079 stage 3):
    /// `min()` / `max()` / `clamp()` mixing a percentage with other units.
    /// Not inherited - inherited lengths are already px.
    pub calc_exprs: Option<std::rc::Rc<Vec<crate::values::CalcExpr>>>,
}

/// An element's custom properties (`--name: value`), shared with its parent
/// until it declares one of its own: inheriting copies a pointer, not the
/// strings, so a variable set on `:root` costs nothing per element
/// (ADR-0073). The empty set allocates nothing.
///
/// Names and values are `Rc<str>` (ADR-0130): an element that declares its
/// own property copies the inherited set, and that copy bumps counts
/// instead of copying every string.
#[derive(Clone, Debug, Default)]
pub struct CustomProps(Option<std::rc::Rc<Vec<CustomProp>>>);

/// One custom property: its name (`--x`) and its value text (ADR-0130).
pub type CustomProp = (std::rc::Rc<str>, std::rc::Rc<str>);

impl PartialEq for CustomProps {
    /// Pointer-equal first: almost every element shares its set with the
    /// root, and styles are compared on every intern / restyle diff.
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => std::rc::Rc::ptr_eq(a, b) || a == b,
            (None, None) => true,
            _ => false,
        }
    }
}

impl CustomProps {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.as_slice()
            .iter()
            .find(|(k, _)| &**k == name)
            .map(|(_, v)| &**v)
    }
    pub fn as_slice(&self) -> &[CustomProp] {
        self.0.as_deref().map_or(&[], |v| v.as_slice())
    }
    /// Set (or replace) `name` - copies the shared set first if needed.
    pub fn set(&mut self, name: &str, value: &str) {
        let v = std::rc::Rc::make_mut(self.0.get_or_insert_with(Default::default));
        match v.iter_mut().find(|(k, _)| &**k == name) {
            Some(slot) => {
                if &*slot.1 != value {
                    slot.1 = std::rc::Rc::from(value);
                }
            }
            None => v.push((std::rc::Rc::from(name), std::rc::Rc::from(value))),
        }
    }
}

/// A block of rarely-set properties shared behind one pointer (ADR-0092):
/// `None` stands for all-initial, so most elements carry 8 bytes instead of
/// the block. Equality is by value - `None` equals a block at its initial
/// values - so interning and the restyle diff don't depend on whether a
/// cascade happened to touch it.
#[derive(Clone, Debug)]
pub struct Rare<T: RareBlock>(Option<std::rc::Rc<T>>);

/// A [`Rare`] block's type: its initial values.
pub trait RareBlock: Clone + PartialEq + 'static {
    /// The all-initial block - a `static`, so reading a style that never
    /// set the block costs a pointer, not a lookup.
    fn initial() -> &'static Self;
}

impl<T: RareBlock> Default for Rare<T> {
    fn default() -> Self {
        Rare(None)
    }
}

// The accessors are a branch and a load, read by layout and paint for every
// box: `inline(always)`, since the release profile's `opt-level = "z"`
// otherwise leaves them as cross-crate calls (ADR-0092).
impl<T: RareBlock> Rare<T> {
    #[inline(always)]
    pub fn get(&self) -> &T {
        match &self.0 {
            Some(rc) => rc,
            None => T::initial(),
        }
    }
    /// For a write: allocates the block on first use, copies a shared one.
    pub fn make_mut(&mut self) -> &mut T {
        let rc = self
            .0
            .get_or_insert_with(|| std::rc::Rc::new(T::initial().clone()));
        std::rc::Rc::make_mut(rc)
    }
    /// Whether this style allocated its own block.
    pub fn is_set(&self) -> bool {
        self.0.is_some()
    }
    /// The same block for sure - both unset, or one shared pointer - with
    /// no field compared.
    #[inline(always)]
    pub fn same(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (None, None) => true,
            (Some(a), Some(b)) => std::rc::Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl<T: RareBlock> PartialEq for Rare<T> {
    fn eq(&self, other: &Self) -> bool {
        self.same(other) || self.get() == other.get()
    }
}

/// The rarely-set **non-inherited** properties (ADR-0092).
#[derive(Clone, Debug, PartialEq)]
pub struct RareStyle {
    pub z_index: Option<i32>,

    // `outline` (ADR-0056): a single uniform ring drawn *outside* the
    // border box, offset by `outline_offset` - unlike `border`, it never
    // affects box size or layout (paint-only, like `box-shadow`).
    // `outline-style: auto` (the initial value) folds to `None` here - same
    // "invisible until requested" default as every `border-*`.
    pub outline_width: f32,
    pub outline_style: BorderStyle,
    pub outline_color: Color,
    pub outline_offset: f32,

    // container queries (ADR-0054)
    pub container_type: ContainerType,
    /// `container-name`: a single name (the common case; a space-separated
    /// list is a rare v1 gap - see the ADR). `None` = no name (`@container`
    /// with no name filter still matches this container).
    pub container_name: Option<Yarn>,

    /// `app-region` (ADR-0058, custom title bars).
    pub app_region: AppRegion,

    /// `material: <name>...` (ADR-0271): the system material this element's
    /// box shows - the names a host picks from (ADR-0270), lowercased and
    /// space-separated, as the paint hands them on; `None` is `none`.
    /// Paint-only.
    pub material: Option<std::sync::Arc<str>>,

    /// grid longhands; `None` unless a `grid-*` property was set. `gap` is
    /// shared with flex. Available with the `grid` feature.
    #[cfg(feature = "grid")]
    pub grid: Option<Box<GridStyle>>,

    /// `vertical-align`
    pub vertical_align: VerticalAlign,
    /// `text-overflow`
    pub text_overflow: TextOverflow,

    /// `behavior: <name>...` - names of native controls to attach to this element
    /// (`rwg-engine`'s behavior registry, ADR-0031). Almost always 0 or 1
    /// name, so a `SmallVec` inline-1 keeps it off the heap for the built-in
    /// case (`behavior: checkbox`); a 2+ list (rare) spills. A change here is
    /// a `Layout` change: attaching a behavior can move geometry.
    pub behavior: SmallVec<[Yarn; 1]>,

    /// bar margins within the reserved gutter (`scrollbar-margin`)
    pub scrollbar_margin: ScrollbarMargin,
    /// thumb inset within the track: (block ends, inline sides) px
    /// (`scrollbar-thumb-margin`)
    pub scrollbar_thumb_margin: (f32, f32),
    /// ADR-0088
    pub scrollbar_gutter: ScrollbarGutter,
    /// `scrollbar-drag` applies to this scroll container only.
    pub scrollbar_drag: ScrollbarDrag,

    /// deferred / raw (parsed by later modules: `transform`, `box-shadow`,
    /// ...) - [`ComputedStyle::raw`] / [`ComputedStyle::raw_get`].
    pub raw: Vec<(String, String)>,

    /// `transition-*` (ADR-0093); `None` = the initial values (nothing
    /// transitions). [`ComputedStyle::transition`].
    pub transition: Option<Box<crate::transition::TransitionStyle>>,

    /// `animation-*` (ADR-0097); `None` = the initial values (nothing
    /// runs). [`ComputedStyle::animation`].
    pub animation: Option<Box<crate::animation::AnimationStyle>>,

    /// `scroll-behavior: smooth`: programmatic, keyboard and in-page
    /// navigation scrolls of this container animate (ADR-0101)
    pub scroll_smooth: bool,

    /// How visible an overlay scrollbar is, 0..=1 - not a CSS property: the
    /// engine lays it into an element's animated style after a scroll and
    /// fades it out (ADR-0100). 0 (hidden) unless the element scrolled
    /// lately.
    pub overlay_bar_alpha: f32,
    /// How wide an overlay scrollbar's thumb is, 0 (thin) ..= 1 (full) -
    /// not a CSS property: the engine widens it while the pointer is on it
    /// (ADR-0112).
    pub overlay_bar_wide: f32,
    /// `border-radius` percentages, of the box's smaller side: top-left,
    /// top-right, bottom-right, bottom-left, added to
    /// [`ComputedStyle::border_radius`]'s px parts (ADR-0115)
    pub border_radius_pct: [f32; 4],
    /// `unicode-bidi` (ADR-0202)
    pub unicode_bidi: UnicodeBidi,
}

impl RareStyle {
    const INITIAL: RareStyle = RareStyle {
        z_index: None,
        outline_width: 3.0,
        outline_style: BorderStyle::None,
        outline_color: Color::BLACK,
        outline_offset: 0.0,
        container_type: ContainerType::Normal,
        container_name: None,
        app_region: AppRegion::None,
        material: None,
        #[cfg(feature = "grid")]
        grid: None,
        vertical_align: VerticalAlign::Baseline,
        text_overflow: TextOverflow::Clip,
        behavior: SmallVec::new_const(),
        scrollbar_margin: ScrollbarMargin::DEFAULT,
        scrollbar_thumb_margin: (0.0, 0.0),
        scrollbar_gutter: ScrollbarGutter::Auto,
        scrollbar_drag: ScrollbarDrag::Live,
        raw: Vec::new(),
        transition: None,
        animation: None,
        overlay_bar_alpha: 0.0,
        overlay_bar_wide: 0.0,
        border_radius_pct: [0.0; 4],
        scroll_smooth: false,
        unicode_bidi: UnicodeBidi::Normal,
    };

    /// The fields `rwg-layout` reads.
    fn layout_differs(&self, o: &Self) -> bool {
        #[cfg(feature = "grid")]
        if self.grid != o.grid {
            return true;
        }
        self.container_type != o.container_type
            || self.container_name != o.container_name

            || self.vertical_align != o.vertical_align
            || self.text_overflow != o.text_overflow
            || self.scrollbar_margin != o.scrollbar_margin
            // Gutter changes alter content geometry even without overflow.
            || self.scrollbar_gutter != o.scrollbar_gutter
            || self.unicode_bidi != o.unicode_bidi
            // attaching / removing a native control can move geometry
            || self.behavior != o.behavior
    }
}

static RARE_STYLE_INITIAL: RareStyle = RareStyle::INITIAL;

/// Native tree formatting contexts, computed through the ordinary cascade.
/// The styles contain no nested tree formatting and do not own DOM nodes.
#[cfg(feature = "tree")]
#[derive(Clone, Debug, PartialEq)]
pub struct TreeFormatting {
    pub expanded: bool,
    pub row: ComputedStyle,
    pub content: ComputedStyle,
    pub expander: ComputedStyle,
}

impl RareBlock for RareStyle {
    #[inline(always)]
    fn initial() -> &'static Self {
        &RARE_STYLE_INITIAL
    }
}

/// The rarely-set **inherited** properties (ADR-0092).
#[derive(Clone, Debug, PartialEq)]
pub struct RareInherited {
    pub letter_spacing: f32,
    /// `text-indent` - first-line inset in px. `em`/`rem` are resolved at
    /// cascade; `%` is not modelled and resolves to 0.
    pub text_indent: f32,
    pub cursor: Option<Yarn>,
    /// visible bar thickness in px (`scrollbar-width`; `auto`=6, `thin`=4,
    /// `none`=0)
    pub scrollbar_width: f32,
    /// (thumb, track) colours (`scrollbar-color`)
    pub scrollbar_color: (Color, Color),
    /// when an overlay bar shows (`scrollbar-reveal`, ADR-0105)
    pub scrollbar_reveal: ScrollbarReveal,
    /// `interpolate-size: allow-keywords` - `width` / `height` transition
    /// to and from `auto` (ADR-0109)
    pub interpolate_size: bool,
    /// `text-transform` (ADR-0122)
    pub text_transform: TextTransform,
    /// the root element's font size, what `rem` is: `<html>` sets it from
    /// its own `font-size` and every element inherits it (ADR-0159). Not a
    /// CSS property.
    pub root_font_size: f32,
    /// `overflow-wrap` (ADR-0147)
    pub overflow_wrap: OverflowWrap,
    /// `word-break` (ADR-0147)
    pub word_break: WordBreak,
    /// `tab-size` (ADR-0148)
    pub tab_size: TabSize,
    /// rwg extension: `tab-key` (ADR-0158)
    pub tab_key: TabKey,
    /// `list-style-type` (ADR-0172)
    pub list_style_type: ListStyleType,
    /// `list-style-position` (ADR-0175)
    pub list_style_position: ListStylePosition,
    /// `interactivity` (ADR-0185)
    pub interactivity: Interactivity,
    /// `caret-color`; `None` is `auto` / `currentcolor`, the element's own
    /// `color` (ADR-0143)
    pub caret_color: Option<Color>,
    /// `caret-shape` (ADR-0143)
    pub caret_shape: CaretShape,
    /// `caret-animation` (ADR-0144)
    pub caret_animation: CaretAnimation,
    /// rwg extension: `caret-blink-time` in ms, how long the caret stays on and then
    /// off; `None` is `auto`, the system's (ADR-0144)
    pub caret_blink_time: Option<f32>,
    /// rwg extension: `caret-foreground`: the colour of the character under a block
    /// caret; `None` is `auto`, the field's background (ADR-0146)
    pub caret_foreground: Option<Color>,
}

impl RareInherited {
    const INITIAL: RareInherited = RareInherited {
        letter_spacing: 0.0,
        text_indent: 0.0,
        cursor: None,
        // System-scrollbar-ish: opaque flat greys (thumb #CDCDCD on a
        // #F0F0F0 track), a square-ish thumb that fills the gutter and
        // runs the full length. 12px is between the classic 17px
        // (SM_CXVSCROLL) and the thin modern overlay bar.
        scrollbar_width: 12.0,
        scrollbar_color: (Color::rgb(0xcd, 0xcd, 0xcd), Color::rgb(0xf0, 0xf0, 0xf0)),
        scrollbar_reveal: ScrollbarReveal::Edge,
        interpolate_size: false,
        text_transform: TextTransform::None,
        root_font_size: INITIAL_FONT_SIZE,
        overflow_wrap: OverflowWrap::Normal,
        word_break: WordBreak::Normal,
        tab_size: TabSize::Spaces(8.0),
        tab_key: TabKey::Focus,
        list_style_type: ListStyleType::Disc,
        list_style_position: ListStylePosition::Outside,
        interactivity: Interactivity::Auto,
        caret_color: None,
        caret_shape: CaretShape::Auto,
        caret_animation: CaretAnimation::Auto,
        caret_blink_time: None,
        caret_foreground: None,
    };

    /// The fields `rwg-layout` reads (text metrics, the reserved gutter,
    /// the text itself through `text-transform`).
    fn layout_differs(&self, o: &Self) -> bool {
        self.letter_spacing != o.letter_spacing
            || self.text_indent != o.text_indent
            || self.scrollbar_width != o.scrollbar_width
            || self.text_transform != o.text_transform
            || self.list_style_type != o.list_style_type
            || self.list_style_position != o.list_style_position
            || self.root_font_size != o.root_font_size
            || self.overflow_wrap != o.overflow_wrap
            || self.word_break != o.word_break
            || self.tab_size != o.tab_size
    }
}

static RARE_INHERITED_INITIAL: RareInherited = RareInherited::INITIAL;

impl RareBlock for RareInherited {
    #[inline(always)]
    fn initial() -> &'static Self {
        &RARE_INHERITED_INITIAL
    }
}

impl ComputedStyle {
    /// Whether a clipped line needs a marker at its inline end.
    pub fn ellipsizes(&self) -> bool {
        matches!(self.overflow_x, Overflow::Hidden | Overflow::Clip)
            && self.rare().text_overflow == TextOverflow::Ellipsis
    }

    /// Initial values for a root element with a 16px default font.
    pub fn initial() -> Self {
        ComputedStyle {
            #[cfg(feature = "tree")]
            tree: None,
            display: Display::Inline,
            list_item: false,
            position: Position::Static,
            box_sizing: BoxSizing::ContentBox,
            inset: SideLengths::AUTO,
            width: LengthValue::Auto,
            height: LengthValue::Auto,
            min_width: LengthValue::Auto,
            min_height: LengthValue::Auto,
            max_width: LengthValue::Auto,
            max_height: LengthValue::Auto,
            margin: SideLengths::ZERO,
            padding: SideLengths::ZERO,
            border_width: SideWidths {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
            border_style: SideStyles {
                top: BorderStyle::None,
                right: BorderStyle::None,
                bottom: BorderStyle::None,
                left: BorderStyle::None,
            },
            border_color: SideColors {
                top: Color::BLACK,
                right: Color::BLACK,
                bottom: Color::BLACK,
                left: Color::BLACK,
            },
            border_radius: CornerRadii::default(),
            current_color: current_color::BORDERS | current_color::OUTLINE,
            radius_pct: false,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: LengthValue::Auto,
            justify_content: AlignKind::FlexStart,
            align_items: AlignKind::Stretch,
            align_self: AlignKind::Auto,
            align_content: AlignKind::Stretch,
            row_gap: LengthValue::Dip(0.0),
            column_gap: LengthValue::Dip(0.0),
            order: 0,
            color: Color::BLACK,
            font_family: Yarn::from_static("system-ui, sans-serif"),
            font_size: INITIAL_FONT_SIZE,
            font_weight: 400,
            font_style: FontStyle::Normal,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Start,
            white_space: WhiteSpace::Normal,
            direction: Direction::Ltr,
            background_color: Color::TRANSPARENT,
            opacity: 1.0,
            visibility: Visibility::Visible,
            pointer_events: PointerEvents::Auto,
            rare: Rare::default(),
            rare_inherited: Rare::default(),
            custom: CustomProps::default(),
            calc_exprs: None,
        }
    }

    /// The expression behind a [`LengthValue::Expr`] of this style.
    pub fn calc_expr(&self, lv: LengthValue) -> Option<&crate::values::CalcExpr> {
        match lv {
            LengthValue::Expr(i) => self.calc_exprs.as_ref()?.get(i as usize),
            _ => None,
        }
    }

    /// Produce the child's starting style: inherited props copied, the rest at
    /// initial. `font_size` inherits (so `em` resolves), as do colour and text
    /// properties.
    pub fn inherit_from(parent: &ComputedStyle) -> Self {
        let mut s = ComputedStyle::initial();
        s.custom = parent.custom.clone(); // a pointer copy, see `CustomProps`
        s.color = parent.color;
        s.font_family = parent.font_family.clone();
        s.font_size = parent.font_size;
        s.font_weight = parent.font_weight;
        s.font_style = parent.font_style;
        s.line_height = parent.line_height;
        s.text_align = parent.text_align;
        s.white_space = parent.white_space;
        s.direction = parent.direction;
        s.visibility = parent.visibility;
        s.pointer_events = parent.pointer_events;
        // letter-spacing, text-indent, cursor, scrollbar-color / -width /
        // -reveal: a pointer copy (ADR-0092)
        s.rare_inherited = parent.rare_inherited.clone();
        s
    }

    /// The outline's colour: `color` while it's `currentcolor` (the
    /// initial value), read here rather than copied, so an element that
    /// never sets an outline keeps sharing the initial rare block
    /// (ADR-0116).
    #[inline(always)]
    pub fn outline_color(&self) -> Color {
        if self.current_color & current_color::OUTLINE != 0 {
            self.color
        } else {
            self.rare().outline_color
        }
    }

    /// Copy `color` into the borders and background that are
    /// `currentcolor` (ADR-0116), except those in `keep` (an animation
    /// drives them). The outline is read through [`Self::outline_color`].
    pub fn apply_current_color(&mut self, keep: u8) {
        use current_color as cc;
        let bits = self.current_color & !keep;
        if bits & (cc::BORDERS | cc::BACKGROUND) == 0 {
            return;
        }
        let c = self.color;
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            if bits & cc::border(side) != 0 {
                match side {
                    Side::Top => self.border_color.top = c,
                    Side::Right => self.border_color.right = c,
                    Side::Bottom => self.border_color.bottom = c,
                    Side::Left => self.border_color.left = c,
                }
            }
        }
        if bits & cc::BACKGROUND != 0 {
            self.background_color = c;
        }
    }

    /// The corner radii in px for a `w` x `h` box: each corner's px part
    /// plus its percentage of the smaller side (ADR-0115). On a square box
    /// that's CSS's own result; on another, a circle where CSS draws an
    /// ellipse.
    #[inline(always)]
    pub fn corner_radii(&self, w: f32, h: f32) -> CornerRadii {
        let r = self.border_radius;
        // a `calc()`'s px part, or an overshooting animation, may be
        // negative; the corner isn't
        if !self.radius_pct {
            // the common case: px only, no read of the rare block
            return CornerRadii {
                tl: r.tl.max(0.0),
                tr: r.tr.max(0.0),
                br: r.br.max(0.0),
                bl: r.bl.max(0.0),
            };
        }
        let p = self.rare().border_radius_pct;
        let side = w.min(h).max(0.0) / 100.0;
        CornerRadii {
            tl: (r.tl + p[0] * side).max(0.0),
            tr: (r.tr + p[1] * side).max(0.0),
            br: (r.br + p[2] * side).max(0.0),
            bl: (r.bl + p[3] * side).max(0.0),
        }
    }

    /// The rarely-set non-inherited properties ([`RareStyle`], ADR-0092).
    #[inline(always)]
    pub fn rare(&self) -> &RareStyle {
        self.rare.get()
    }
    /// ...for the cascade to set one (copies the shared block first).
    pub fn rare_mut(&mut self) -> &mut RareStyle {
        self.rare.make_mut()
    }
    /// The rarely-set inherited properties ([`RareInherited`], ADR-0092).
    #[inline(always)]
    pub fn inh(&self) -> &RareInherited {
        self.rare_inherited.get()
    }
    /// ...for the cascade to set one (copies the shared block first).
    pub fn inh_mut(&mut self) -> &mut RareInherited {
        self.rare_inherited.make_mut()
    }

    /// The grid longhands, or a shared empty default when no `grid-*` property
    /// was set (a grid container with no template still lays out).
    #[cfg(feature = "grid")]
    pub fn grid(&self) -> &GridStyle {
        static EMPTY: GridStyle = GridStyle {
            template_columns: Vec::new(),
            template_rows: Vec::new(),
            auto_flow: GridAutoFlow::Row,
            column: GridLine {
                start: GridPlacement::Auto,
                end: GridPlacement::Auto,
            },
            row: GridLine {
                start: GridPlacement::Auto,
                end: GridPlacement::Auto,
            },
        };
        self.rare().grid.as_deref().unwrap_or(&EMPTY)
    }

    /// Grid longhands for mutation during the cascade - allocates the `Box` on
    /// first use.
    #[cfg(feature = "grid")]
    pub fn grid_mut(&mut self) -> &mut GridStyle {
        self.rare_mut().grid.get_or_insert_with(Box::default)
    }

    /// The element's transitions, if any could run - some listed property
    /// with a positive duration or delay (ADR-0093).
    #[inline]
    pub fn transition(&self) -> Option<&crate::transition::TransitionStyle> {
        self.rare
            .0
            .as_deref()?
            .transition
            .as_deref()
            .filter(|t| t.any())
    }

    /// The element's `animation-*` lists, if any slot names an animation
    /// (ADR-0097).
    #[inline]
    pub fn animation(&self) -> Option<&crate::animation::AnimationStyle> {
        self.rare
            .0
            .as_deref()?
            .animation
            .as_deref()
            .filter(|a| a.any())
    }

    /// The deferred properties a later module parses (`transform`,
    /// `box-shadow`, ...), as `(name, value)`.
    #[inline(always)]
    pub fn raw(&self) -> &[(String, String)] {
        &self.rare().raw
    }

    /// A deferred property's value. Hit-testing asks every box for
    /// `transform`: a style without a rare block answers at once.
    #[inline]
    pub fn raw_get(&self, name: &str) -> Option<&str> {
        self.rare
            .0
            .as_deref()?
            .raw
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    pub fn custom_get(&self, name: &str) -> Option<&str> {
        self.custom.get(name)
    }

    /// Whether this box is the containing block of its `position: fixed`
    /// descendants, which then stay in it instead of the viewport
    /// (ADR-0177): a `transform`, `perspective`, `filter` or
    /// `backdrop-filter` other than `none`, `contain: paint` / `layout` /
    /// `strict` / `content`, or a `will-change` naming one of the first
    /// four.
    pub fn contains_fixed(&self) -> bool {
        let Some(rare) = self.rare.0.as_deref() else {
            return false; // nothing raw at all: the common case
        };
        rare.raw.iter().any(|(k, v)| {
            let v = v.trim();
            match k.as_str() {
                ident::TRANSFORM | "perspective" | "filter" | "backdrop-filter" => {
                    !v.eq_ignore_ascii_case(ident::NONE)
                }
                "contain" => v.split_ascii_whitespace().any(|w| {
                    ["paint", "layout", "strict", ident::CONTENT]
                        .iter()
                        .any(|c| w.eq_ignore_ascii_case(c))
                }),
                "will-change" => v.split(',').any(|w| {
                    [ident::TRANSFORM, "perspective", "filter", "backdrop-filter"]
                        .iter()
                        .any(|c| w.trim().eq_ignore_ascii_case(c))
                }),
                _ => false,
            }
        })
    }

    /// Do any fields that `rwg-layout` (taffy geometry + text measurement) reads
    /// differ? If so a change is at least `Layout`.
    fn layout_fields_differ(&self, o: &Self) -> bool {
        #[cfg(feature = "tree")]
        match (&self.tree, &o.tree) {
            (Some(a), Some(b)) => {
                if a.expanded != b.expanded
                    || a.row.layout_fields_differ(&b.row)
                    || a.content.layout_fields_differ(&b.content)
                    || a.expander.layout_fields_differ(&b.expander)
                {
                    return true;
                }
            }
            (None, None) => {}
            _ => return true,
        }
        self.display != o.display
            || self.position != o.position
            || self.box_sizing != o.box_sizing
            || self.inset != o.inset
            || self.width != o.width
            || self.height != o.height
            || self.min_width != o.min_width
            || self.min_height != o.min_height
            || self.max_width != o.max_width
            || self.max_height != o.max_height
            || self.margin != o.margin
            || self.padding != o.padding
            || self.border_width != o.border_width
            || self.border_style != o.border_style // none/hidden -> 0 width in layout
            || self.overflow_x != o.overflow_x
            || self.overflow_y != o.overflow_y
            || self.list_item != o.list_item
            || self.flex_direction != o.flex_direction
            || self.flex_wrap != o.flex_wrap
            || self.flex_grow != o.flex_grow
            || self.flex_shrink != o.flex_shrink
            || self.flex_basis != o.flex_basis
            || self.justify_content != o.justify_content
            || self.align_items != o.align_items
            || self.align_self != o.align_self
            || self.align_content != o.align_content
            || self.row_gap != o.row_gap
            || self.column_gap != o.column_gap
            // grid, containers, vertical-align, scrollbar margins, behavior
            || (!self.rare.same(&o.rare) && self.rare().layout_differs(o.rare()))
            // text metrics
            || self.font_family != o.font_family
            || self.font_size != o.font_size
            || self.font_weight != o.font_weight
            || self.font_style != o.font_style
            || self.line_height != o.line_height
            || self.white_space != o.white_space
            // lines are aligned as they're laid out (ADR-0176)
            || self.text_align != o.text_align
            || self.direction != o.direction
            // letter-spacing, text-indent, the reserved scrollbar width
            || (!self.rare_inherited.same(&o.rare_inherited)
                && self.inh().layout_differs(o.inh()))
    }

    /// Classify a change from `self` (previous) to `new`. `None` = identical.
    /// `Paint` = only paint-time fields differ (colour, opacity, radius,
    /// box-shadow, ...); text paints in its element's current colour, not
    /// the copy its lines took at layout (ADR-0176). `Layout` = geometry
    /// may have moved.
    pub fn diff_kind(&self, new: &Self) -> Option<ChangeKind> {
        if self.layout_fields_differ(new) {
            return Some(ChangeKind::Layout);
        }
        if self != new {
            return Some(ChangeKind::Paint);
        }
        None
    }

    /// A fast non-cryptographic digest of a high-entropy subset of the fields -
    /// the bucket key for the engine's `Rc<ComputedStyle>` intern pool
    /// (ADR-0027). It is **not** exhaustive: two unequal styles may share a
    /// fingerprint, so the pool still confirms with `PartialEq`.
    /// Correctness never depends on which fields are hashed here - only pool
    /// efficiency does. Add high-variance fields when they appear.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        #[cfg(feature = "tree")]
        if let Some(tree) = &self.tree {
            tree.expanded.hash(&mut h);
            tree.row.fingerprint().hash(&mut h);
            tree.content.fingerprint().hash(&mut h);
            tree.expander.fingerprint().hash(&mut h);
        }

        (self.display as u8).hash(&mut h);
        self.list_item.hash(&mut h);
        (self.position as u8).hash(&mut h);
        (self.box_sizing as u8).hash(&mut h);
        (self.visibility as u8).hash(&mut h);
        (self.pointer_events as u8).hash(&mut h);
        (self.text_align as u8).hash(&mut h);
        (self.direction as u8).hash(&mut h);
        (self.white_space as u8).hash(&mut h);
        (self.overflow_x as u8).hash(&mut h);
        (self.overflow_y as u8).hash(&mut h);
        (self.font_style as u8).hash(&mut h);
        (self.flex_direction as u8).hash(&mut h);
        self.font_weight.hash(&mut h);
        self.rare().z_index.hash(&mut h);
        self.color.hash(&mut h);
        self.background_color.hash(&mut h);
        self.border_color.top.hash(&mut h);
        self.border_color.left.hash(&mut h);
        for b in [
            self.font_size,
            self.line_height_px(),
            self.inh().letter_spacing,
            self.opacity,
            self.flex_grow,
            self.flex_shrink,
        ] {
            b.to_bits().hash(&mut h);
        }
        for lv in [self.width, self.height, self.min_width, self.max_width] {
            lv_fingerprint(lv).hash(&mut h);
        }
        self.font_family.hash(&mut h);
        let behavior = &self.rare().behavior;
        behavior.len().hash(&mut h);
        for b in behavior {
            b.hash(&mut h);
        }
        h.finish()
    }
}

fn lv_fingerprint(lv: LengthValue) -> u64 {
    let (tag, v) = match lv {
        LengthValue::Auto => (0u64, 0.0f32),
        LengthValue::Dip(v) => (1, v),
        LengthValue::Percent(v) => (2, v),
        LengthValue::Em(v) => (3, v),
        LengthValue::Rem(v) => (4, v),
        LengthValue::Vw(v) => (5, v),
        LengthValue::Vh(v) => (6, v),
        LengthValue::Vmin(v) => (7, v),
        LengthValue::Vmax(v) => (8, v),
        LengthValue::Cqw(v) => (9, v),
        LengthValue::Cqh(v) => (10, v),
        LengthValue::Cqi(v) => (11, v),
        LengthValue::Cqb(v) => (12, v),
        LengthValue::Cqmin(v) => (13, v),
        LengthValue::Cqmax(v) => (14, v),
        LengthValue::Calc { px, centipercent } => {
            return (15u64 << 56) ^ ((centipercent as u16 as u64) << 32) ^ px.to_bits() as u64;
        }
        LengthValue::Expr(i) => (16, f32::from_bits(i as u32)),
        LengthValue::MinContent => (17, 0.0),
        LengthValue::MaxContent => (18, 0.0),
        LengthValue::FitContent => (19, 0.0),
    };
    (tag << 32) | v.to_bits() as u64
}

// ---------------------------------------------------------------------------
// Declaration model
// ---------------------------------------------------------------------------

impl Setter {
    /// This side-bound setter on `side` instead (a logical property's
    /// resolution, ADR-0202); any other setter as it is.
    pub fn on_side(&self, side: Side) -> Setter {
        use Setter::*;
        match self {
            Margin(_, l) => Margin(side, *l),
            Padding(_, l) => Padding(side, *l),
            Inset(_, l) => Inset(side, *l),
            BorderWidth(_, w) => BorderWidth(side, *w),
            BorderStyleSide(_, v) => BorderStyleSide(side, *v),
            BorderColorSide(_, c) => BorderColorSide(side, *c),
            CurrentColor(_) => CurrentColor(current_color::border(side)),
            other => other.clone(),
        }
    }
}

/// A parsed longhand declaration (shorthands already expanded).
#[derive(Clone, Debug)]
pub struct LonghandDecl {
    pub setter: Setter,
    pub important: bool,
}

/// A closure-free, `Clone`able instruction to mutate one field of
/// [`ComputedStyle`]. Enum instead of `Box<dyn Fn>` so rules stay `Clone` and
/// cheap to store.
#[derive(Clone, Debug)]
pub enum Setter {
    /// A logical inline-axis property (`margin-inline-start`, ..., ADR-0202):
    /// the side-bound setter it stands for, applied on the side `edge` is
    /// under the element's own `direction`.
    Inline(InlineEdge, Box<Setter>),
    Direction(Direction),
    UnicodeBidi(UnicodeBidi),
    Display(Display),
    Position(Position),
    BoxSizing(BoxSizing),
    Inset(Side, LengthValue),
    Width(LengthValue),
    Height(LengthValue),
    MinWidth(LengthValue),
    MinHeight(LengthValue),
    MaxWidth(LengthValue),
    MaxHeight(LengthValue),
    Margin(Side, LengthValue),
    Padding(Side, LengthValue),
    BorderWidth(Side, f32),
    BorderStyleSide(Side, BorderStyle),
    BorderColorSide(Side, Color),
    /// `border-radius`: top-left, top-right, bottom-right, bottom-left
    BorderRadius([LengthValue; 4]),
    /// one corner's longhand (`border-top-left-radius`, ...), its index as in
    /// [`Setter::BorderRadius`]
    BorderCornerRadius(usize, LengthValue),
    /// `currentcolor` for the [`current_color`] bits given (ADR-0116)
    CurrentColor(u8),
    /// a CSS-wide keyword for one longhand (ADR-0123), resolved by the
    /// cascade where the parent is known
    Global(String, crate::global::GlobalKeyword),
    OverflowX(Overflow),
    OverflowY(Overflow),
    ZIndex(Option<i32>),
    OutlineWidth(f32),
    OutlineStyle(BorderStyle),
    OutlineColor(Color),
    OutlineOffset(f32),
    ContainerType(ContainerType),
    ContainerName(Option<String>),
    AppRegion(AppRegion),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    FlexGrow(f32),
    FlexShrink(f32),
    FlexBasis(LengthValue),
    JustifyContent(AlignKind),
    AlignItems(AlignKind),
    AlignSelf(AlignKind),
    AlignContent(AlignKind),
    RowGap(LengthValue),
    ColumnGap(LengthValue),
    Order(i32),
    #[cfg(feature = "grid")]
    GridTemplateColumns(Vec<TrackSize>),
    #[cfg(feature = "grid")]
    GridTemplateRows(Vec<TrackSize>),
    #[cfg(feature = "grid")]
    GridAutoFlow(GridAutoFlow),
    #[cfg(feature = "grid")]
    GridColumn(GridLine),
    #[cfg(feature = "grid")]
    GridRow(GridLine),
    Color(Color),
    FontFamily(String),
    FontSize(LengthValue),
    FontWeight(u16),
    FontStyleP(FontStyle),
    LineHeightP(LineHeight),
    TextAlign(TextAlign),
    WhiteSpace(WhiteSpace),
    LetterSpacing(LengthValue),
    VerticalAlign(VerticalAlign),
    TextOverflow(TextOverflow),
    TextIndent(LengthValue),
    BackgroundColor(Color),
    Opacity(f32),
    Visibility(Visibility),
    PointerEvents(PointerEvents),
    Cursor(Option<String>),
    /// `behavior: <name>...` - empty list clears (also `none`).
    Behavior(SmallVec<[Yarn; 1]>),
    /// `material: <name>...` (ADR-0271) - `None` is `none`.
    Material(Option<std::sync::Arc<str>>),
    ScrollbarWidth(LengthValue),
    ScrollbarColor(Color, Color),
    ScrollbarMarginEnds(Option<LengthValue>),
    ScrollbarMarginInner(LengthValue),
    ScrollbarMarginOuter(LengthValue),
    ScrollbarThumbMargin(LengthValue, LengthValue),
    ScrollbarGutter(ScrollbarGutter),
    ScrollbarDrag(ScrollbarDrag),
    ScrollbarReveal(ScrollbarReveal),
    /// `interpolate-size`: `allow-keywords` is `true` (ADR-0109)
    InterpolateSize(bool),
    TextTransform(TextTransform),
    OverflowWrap(OverflowWrap),
    WordBreak(WordBreak),
    /// `tab-size: <number>`, in spaces (ADR-0148)
    TabSpaces(f32),
    /// `tab-size: <length>`
    TabLength(LengthValue),
    /// rwg extension: `tab-key` (ADR-0158)
    TabKey(TabKey),
    /// `display: list-item` or not (ADR-0172); every `display` sets it
    ListItem(bool),
    /// `list-style-type` (ADR-0172)
    ListStyleType(ListStyleType),
    /// `list-style-position` (ADR-0175)
    ListStylePosition(ListStylePosition),
    /// `interactivity` (ADR-0185)
    Interactivity(Interactivity),
    /// `caret-color`: `None` is `auto` / `currentcolor` (ADR-0143)
    CaretColor(Option<Color>),
    CaretShape(CaretShape),
    CaretAnimation(CaretAnimation),
    /// rwg extension: `caret-blink-time` in ms; `None` is `auto` (ADR-0144)
    CaretBlinkTime(Option<f32>),
    /// rwg extension: `caret-foreground`; `None` is `auto` (ADR-0146)
    CaretForeground(Option<Color>),
    /// the `transition-*` lists (ADR-0093); the shorthand sets all five
    TransitionProperty(Vec<crate::transition::TransitionProperty>),
    TransitionDuration(Vec<f32>),
    TransitionDelay(Vec<f32>),
    TransitionTimingFunction(Vec<crate::transition::Easing>),
    TransitionBehavior(Vec<bool>),
    /// `scroll-behavior: smooth` (ADR-0101)
    ScrollBehaviorSmooth(bool),
    /// the `animation-*` lists (ADR-0097); the shorthand sets all eight
    AnimationName(Vec<Option<Yarn>>),
    AnimationDuration(Vec<f32>),
    AnimationTimingFunction(Vec<crate::transition::Easing>),
    AnimationDelay(Vec<f32>),
    AnimationIterationCount(Vec<f32>),
    AnimationDirection(Vec<crate::animation::AnimationDirection>),
    AnimationFillMode(Vec<crate::animation::FillMode>),
    AnimationPlayState(Vec<bool>),
    Raw(String, String),
    Custom(String, String),
    /// A declaration whose value uses `var()` (property name, lower-cased;
    /// value as written). It can't be parsed until the element's custom
    /// properties are known, so the cascade substitutes and parses it at
    /// its place in priority order (ADR-0073).
    Pending(String, String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

// ---------------------------------------------------------------------------
// Parsing a declaration
// ---------------------------------------------------------------------------

impl Setter {
    /// One of the `animation-*` longhands - ignored inside a keyframe
    /// (CSS Animations).
    pub fn is_animation(&self) -> bool {
        matches!(
            self,
            Setter::AnimationName(_)
                | Setter::AnimationDuration(_)
                | Setter::AnimationTimingFunction(_)
                | Setter::AnimationDelay(_)
                | Setter::AnimationIterationCount(_)
                | Setter::AnimationDirection(_)
                | Setter::AnimationFillMode(_)
                | Setter::AnimationPlayState(_)
        )
    }
}

mod parse;

pub use parse::parse_declaration;

#[cfg(test)]
mod tests;
