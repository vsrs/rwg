//! `rwg-css` - stylesheet tokenizer, selector engine, value parser and cascade.
//!
//! Scope is a pragmatic subset of CSS with mainstream semantics (see
//! `../../docs/architecture.md` section 4,
//! `../../docs/adrs/ADR-0005.md`
//! / `../../docs/adrs/ADR-0016.md`). No
//! `cssparser` / `selectors` dependency.
//!
//! Pipeline: [`tokenizer`] -> [`parser`] (stylesheet) / [`selector`] ->
//! [`cascade`] -> [`properties::ComputedStyle`].
//!
//! Two hooks the engine's incremental paths rely on:
//! [`properties::ComputedStyle::diff_kind`] (Layout vs Paint change
//! classification - ADR-0025) and [`properties::ComputedStyle::fingerprint`]
//! (bucket key for the engine's `Rc` intern pool - ADR-0027).
//! [`cascade::Stylist::style_sharing`] tells the engine which tags may reuse a
//! sibling's computed style (ADR-0029). Identifier-ish strings use
//! [`byteyarn::Yarn`].

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

pub mod tokenizer;

pub mod selector;

pub mod state;

/// Canonical identifiers shared by the style and DOM layers.
pub use rwg_value::names::ident;

pub mod named_colors;

pub mod values;

pub mod properties;

pub mod parser;

pub mod cascade;

mod calc;

mod rule_index;
// `@media` / `@container` conditions (ADR-0114)
mod query;

pub mod ua;

// `AccentColor`, `Highlight`, ... as the host's colours (ADR-0257)
pub mod system_colors;

pub mod functions;

pub mod transition;

pub mod transform;

pub mod shadow;

pub mod animation;

// `content` of pseudo-elements (ADR-0180)
pub mod content;

// `inherit` / `initial` / `unset` / `revert` (ADR-0123)
pub mod global;

pub use properties::{ChangeKind, ComputedStyle, Rare, RareBlock, RareInherited, RareStyle};
pub use selector::{ElementRef, Selector, SelectorList, Specificity};

/// Origin of a declaration block, ordered lowest->highest priority.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Origin {
    /// engine `master` stylesheet
    UserAgent,
    /// host-provided global stylesheet
    User,
    /// document `<style>` / linked sheets
    Author,
    /// `element.style` inline
    Inline,
}
