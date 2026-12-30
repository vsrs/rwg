//! Selector parsing, specificity and matching. Hand-rolled - no third-party
//! `selectors` crate (ADR-0005 / ADR-0016).
//!
//! Matching is a recursion over the [`ComplexSelector`] *right to left*
//! (`match_complex` starts at the subject compound and walks combinators
//! leftward through ancestors / previous siblings), with cheap checks first
//! (tag, id, class, attr, then structural pseudos). Elements are queried
//! through the string-based [`ElementRef`] trait, independently of their name
//! storage. The DOM uses compact [`byteyarn::Yarn`] strings (ADR-0027), without
//! a global string interner.
//!
//! For sibling style sharing (ADR-0029) the cascade classifies each selector
//! with the structural / sibling-combinator predicates here - those are the
//! selectors that make two otherwise-identical siblings compute differently.
//!
//! Supported grammar (subset, extend as needed):
//! ```text
//! selector-list  := complex ( ',' complex )*
//! complex        := compound ( combinator compound )*
//! combinator     := '>' | '+' | '~' | <whitespace>
//! compound       := ( type | '*' | '&' )? ( '#'id | '.'class | '['attr']' | ':'pseudo | '&' )*
//! attr           := ident ( ('=' | '~=' | '|=' | '^=' | '$=' | '*=') (ident|string) )?  'i'?
//! pseudo-class    := hover|active|focus|focus-within|focus-visible|checked|disabled|
//!                    enabled|first-child|last-child|only-child|first-of-type|
//!                    last-of-type|only-of-type|root|empty|nth-child(An+B)|
//!                    nth-last-child(An+B)|nth-of-type(An+B)|nth-last-of-type(An+B)|
//!                    not(compound)|is(list)|where(list)|state(name)|target|default|current|owner
//!
//! `:link` / `:visited` are **not supported** - no history model, and a
//! privacy-safe `:visited` is more trouble than it is worth. An unknown
//! `:name` still parses (as a dynamic state that is simply never set), so
//! `a:link` is inert rather than an error.
//! pseudo-element  := ::before | ::after | ::selection | ::marker | ::placeholder
//! ```
//!
//! **Native CSS nesting** (ADR-0053): `&` parses as [`SimpleSelector::Nesting`],
//! a placeholder resolved by [`resolve_nesting`] once the enclosing rule's own
//! (already-parsed) selector list is known - `parser.rs` calls it once per
//! nested rule, at parse time, producing a fully flattened, ordinary
//! `SelectorList` with no trace of nesting left in it. A selector with no
//! explicit `&` anywhere is treated as `& <selector>` (implicit descendant of
//! the parent), matching the spec's own rule for bare nesting. A `Nesting`
//! marker that survives to matching time (nesting used outside any nested
//! context, where there is no parent to resolve it against) matches nothing -
//! fails closed, not open.

use crate::state::{State, StateKind};
use crate::tokenizer::{Token, Tokenizer};
use rwg_value::names::ident;

/// The nearest ancestor query container's resolved info, as of the last
/// completed layout (ADR-0054). Returned by value (not `Copy`-bound like
/// `ElementRef` itself) since it's produced once per lookup, not stored.
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerInfo {
    pub container_type: crate::properties::ContainerType,
    pub name: Option<String>,
    /// (inline/width, block/height) content-box size in px. `None` when the
    /// container exists (has `container-type` set) but hasn't been through a
    /// layout pass yet - treated the same as "no eligible container" by
    /// every caller (CSS's own "compute to zero" / "condition doesn't match"
    /// fallback), never a guess.
    pub size: Option<(f32, f32)>,
}

/// One thing an element is filed by in a stylesheet's rule index
/// ([`ElementRef::index_keys`], ADR-0078).
#[derive(Clone, Copy, Debug)]
pub enum IndexKey<'a> {
    Tag(&'a str),
    Id(&'a str),
    Class(&'a str),
}

/// Everything the matcher needs to ask about an element. Implemented by `rwg-dom`.
///
/// String queries leave name storage to the implementor; the DOM uses compact
/// `Yarn` strings. [`Self::attr`] returns an owned value, while callback queries
/// such as [`Self::attr_matches`] can inspect borrowed text.
pub trait ElementRef: Sized + Copy {
    fn parent(self) -> Option<Self>;
    fn prev_sibling_element(self) -> Option<Self>;
    fn has_local_name(self, name: &str) -> bool;
    fn has_id(self, id: &str) -> bool;
    fn has_class(self, class: &str) -> bool;
    fn attr(self, name: &str) -> Option<String>;
    fn has_attr(self, name: &str) -> bool;
    /// Does attribute `name` exist with a value `f` accepts? Attribute
    /// selectors ask this (ADR-0137). The default copies the value through
    /// `attr`; a tree holding the text lends it instead.
    fn attr_matches(self, name: &str, f: &mut dyn FnMut(&str) -> bool) -> bool {
        self.attr(name).is_some_and(|v| f(&v))
    }
    fn is_root(self) -> bool;
    fn is_empty_element(self) -> bool;
    fn nth_child_index(self) -> u32; // 1-based among element siblings
    fn nth_of_type_index(self) -> u32;
    fn sibling_element_count(self) -> u32;
    fn same_type_sibling_count(self) -> u32;
    /// Whether the element is in `state` (`:hover`, `:checked`, a custom
    /// state, ...; ADR-0191).
    fn has_state(self, state: &State) -> bool;

    /// A disabled scope host (ADR-0134): with its own `disabled`, the form
    /// controls inside it match `:disabled`, as inside a `<fieldset
    /// disabled>`. Default: none.
    fn is_disabled_scope(self) -> bool {
        false
    }

    /// The nearest ancestor (never `self`) that is a size query container
    /// matching `name` - CSS's own container selection algorithm
    /// (ADR-0054): an ancestor with `container-type` set but a non-matching
    /// name is skipped, not treated as disqualifying: the search continues
    /// further up. `name: None` matches the nearest container regardless of
    /// its name (a plain `cqw` used with no enclosing `@container`).
    /// Default: no container-query support (existing `ElementRef`
    /// implementors need no change) - always `None`.
    fn nearest_container(self, name: Option<&str>) -> Option<ContainerInfo> {
        let _ = name;
        None
    }

    /// Hand `f` this element's tag, its id (if any) and each of its classes -
    /// what `has_local_name` / `has_id` / `has_class` would accept - and
    /// return `true`. The cascade then tests rules filed under those keys
    /// and attribute subjects accepted by `has_attr` (ADR-0078, ADR-0289).
    /// Listing one too few makes rules silently not
    /// apply. Default: `false`, "can't list" - every rule is tested.
    fn index_keys(self, f: &mut dyn FnMut(IndexKey<'_>)) -> bool {
        let _ = f;
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Combinator {
    Descendant,
    Child,
    NextSibling,
    LaterSibling,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttrMatch {
    Exists,
    Equals(String),
    Includes(String),  // ~=
    DashMatch(String), // |=
    Prefix(String),    // ^=
    Suffix(String),    // $=
    Substring(String), // *=
}

#[derive(Clone, Debug, PartialEq)]
pub enum SimpleSelector {
    Type(String),
    Universal,
    Id(String),
    Class(String),
    Attr {
        name: String,
        op: AttrMatch,
        case_insensitive: bool,
    },
    /// boolean/dynamic pseudo-class handled through `ElementRef::has_state` or
    /// a structural check
    Pseudo(PseudoClass),
    /// `::before` etc. - recorded but never matches a real element; used by the
    /// engine to synthesize pseudo-element boxes.
    PseudoElement(String),
    /// `&` - the CSS nesting selector (ADR-0053). A parse-time placeholder:
    /// [`resolve_nesting`] replaces it with the enclosing rule's own selector
    /// before matching ever runs, so `match_simple` seeing one live means
    /// nesting was used somewhere with no parent to resolve against.
    Nesting,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PseudoClass {
    /// an element state: `:hover`, `:checked`, `:state(name)`, ...
    State(State),
    /// computed from the element, not a state (ADR-0113, ADR-0117)
    Enabled,
    Disabled,
    ReadWrite,
    ReadOnly,
    FirstChild,
    LastChild,
    OnlyChild,
    FirstOfType,
    LastOfType,
    OnlyOfType,
    Root,
    Empty,
    NthChild(Nth),
    NthLastChild(Nth),
    NthOfType(Nth),
    NthLastOfType(Nth),
    Not(Vec<CompoundSelector>),
    Is(Vec<CompoundSelector>),
    Where(Vec<CompoundSelector>),
    /// `:dir(rtl)` (`true`) / `:dir(ltr)` (ADR-0202): the nearest `dir`
    /// attribute up from the element says, else left-to-right
    Dir(bool),
}

/// `An+B`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nth {
    pub a: i32,
    pub b: i32,
}

impl Nth {
    pub fn matches(self, index: u32) -> bool {
        let i = index as i32;
        if self.a == 0 {
            i == self.b
        } else {
            let n = (i - self.b) as f64 / self.a as f64;
            n.fract() == 0.0 && n >= 0.0
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct CompoundSelector {
    pub simples: Vec<SimpleSelector>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComplexSelector {
    /// compounds in *matching* order: rightmost (the subject) first, each with
    /// the combinator that links it to the previous (more-leftward) compound.
    pub parts: Vec<(CompoundSelector, Option<Combinator>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Specificity {
    pub a: u16, // ids
    pub b: u16, // classes, attrs, pseudo-classes
    pub c: u16, // types, pseudo-elements
}

impl Specificity {
    pub fn as_u32(self) -> u32 {
        (self.a as u32) << 20 | (self.b as u32) << 10 | (self.c as u32)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    pub complex: ComplexSelector,
    pub specificity: Specificity,
    pub has_pseudo_element: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectorList(pub Vec<Selector>);

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub struct SelectorParseError(pub String);

pub fn parse_selector_list(input: &str) -> Result<SelectorList, SelectorParseError> {
    let mut p = SelParser::new(input);
    let list = p.parse_list()?;
    Ok(list)
}

// ---------------------------------------------------------------------------
// Nesting resolution (ADR-0053)
// ---------------------------------------------------------------------------

/// Flatten a nested rule's own (possibly `&`-bearing) selector list against
/// its enclosing rule's already-resolved selector list, into an ordinary,
/// nesting-free `SelectorList` -- the full NxM expansion (each of `parent`'s
/// alternatives combined with each of `child`'s).
///
/// `parser.rs` calls this once per nested rule, at parse time, so nothing
/// downstream of parsing (cascade matching, specificity comparison) ever has
/// to know nesting exists.
pub fn resolve_nesting(parent: &SelectorList, child: &SelectorList) -> SelectorList {
    let mut out = Vec::with_capacity(parent.0.len() * child.0.len());
    for p in &parent.0 {
        for c in &child.0 {
            out.push(resolve_one(p, c));
        }
    }
    SelectorList(out)
}

fn resolve_one(parent: &Selector, child: &Selector) -> Selector {
    let mut saw_nesting = false;
    let mut new_parts: Vec<(CompoundSelector, Option<Combinator>)> = Vec::new();
    for (compound, comb) in &child.complex.parts {
        if compound
            .simples
            .iter()
            .any(|s| matches!(s, SimpleSelector::Nesting))
        {
            saw_nesting = true;
        }
        new_parts.extend(splice_compound(&parent.complex.parts, compound, *comb));
    }
    if !saw_nesting {
        // No explicit `&` anywhere: CSS treats this as `& <selector>` --
        // implicit descendant of the parent. `new_parts` above is just a
        // clone of the child's own chain (splice_compound is a no-op on a
        // Nesting-free compound), so connect its ancestor-most end to the
        // parent's subject via Descendant and append the parent's chain.
        if let Some(last) = new_parts.last_mut() {
            last.1 = Some(Combinator::Descendant);
        }
        new_parts.extend(parent.complex.parts.iter().cloned());
    }
    Selector {
        complex: ComplexSelector { parts: new_parts },
        specificity: Specificity {
            a: parent.specificity.a + child.specificity.a,
            b: parent.specificity.b + child.specificity.b,
            c: parent.specificity.c + child.specificity.c,
        },
        has_pseudo_element: child.has_pseudo_element.clone(),
    }
}

/// Expand one compound of the *child* selector: if it carries no `&`, it
/// passes through unchanged (the overwhelmingly common case, for every
/// compound of a selector that doesn't reference the parent at that
/// position). If it does, `&`'s own specificity was already excluded when
/// the child was parsed (`accumulate_specificity`'s `Nesting => {}`), so the
/// parent's whole compound chain splices in in its place:
///
/// * a **bare** `&` (no other simple selectors in that compound) disappears
///   entirely -- the parent's chain continues directly where it was;
/// * `&` combined with other simples (`&:hover`, `&.active`) merges those
///   simples into the parent's own *subject* compound (so `.card { &:hover
///   {} }` becomes `.card:hover`), then the rest of the parent's ancestor
///   chain follows.
///
/// `combinator_out` is what `compound` connects to further up the child's
/// own chain (`comb` in the caller) -- preserved on whichever compound ends
/// up last in the spliced-in sequence, so the chain stays connected past the
/// substitution point.
fn splice_compound(
    parent_parts: &[(CompoundSelector, Option<Combinator>)],
    compound: &CompoundSelector,
    combinator_out: Option<Combinator>,
) -> Vec<(CompoundSelector, Option<Combinator>)> {
    if !compound
        .simples
        .iter()
        .any(|s| matches!(s, SimpleSelector::Nesting))
    {
        return vec![(compound.clone(), combinator_out)];
    }
    let other_simples: Vec<SimpleSelector> = compound
        .simples
        .iter()
        .filter(|s| !matches!(s, SimpleSelector::Nesting))
        .cloned()
        .collect();
    let mut out = Vec::with_capacity(parent_parts.len());
    let last = parent_parts.len().saturating_sub(1);
    if other_simples.is_empty() {
        // Bare `&`: the parent's whole chain splices in as-is.
        for (i, (pc, pcomb)) in parent_parts.iter().enumerate() {
            out.push((pc.clone(), if i == last { combinator_out } else { *pcomb }));
        }
    } else {
        // `&` plus other simples: merge with the parent's subject compound.
        let mut merged = parent_parts[0].0.clone();
        merged.simples.extend(other_simples);
        let first_comb = if last == 0 {
            combinator_out
        } else {
            parent_parts[0].1
        };
        out.push((merged, first_comb));
        for (i, (pc, pcomb)) in parent_parts.iter().enumerate().skip(1) {
            out.push((pc.clone(), if i == last { combinator_out } else { *pcomb }));
        }
    }
    out
}

struct SelParser<'i> {
    toks: Vec<Token<'i>>,
    i: usize,
}

impl<'i> SelParser<'i> {
    fn new(src: &'i str) -> Self {
        let mut t = Tokenizer::new(src);
        let mut toks = Vec::new();
        loop {
            match t.next_token() {
                Token::Eof => break,
                tok => toks.push(tok),
            }
        }
        SelParser { toks, i: 0 }
    }

    fn peek(&self) -> Option<&Token<'i>> {
        self.toks.get(self.i)
    }
    fn bump(&mut self) -> Option<Token<'i>> {
        let t = self.toks.get(self.i).cloned();
        if t.is_some() {
            self.i += 1;
        }
        t
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(Token::Whitespace)) {
            self.i += 1;
        }
    }
    fn has_ws(&self) -> bool {
        matches!(self.peek(), Some(Token::Whitespace))
    }

    fn parse_list(&mut self) -> Result<SelectorList, SelectorParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            let sel = self.parse_complex()?;
            out.push(sel);
            self.skip_ws();
            match self.peek() {
                Some(Token::Comma) => {
                    self.i += 1;
                    continue;
                }
                None => break,
                other => {
                    return Err(SelectorParseError(format!(
                        "unexpected token in selector list: {other:?}"
                    )));
                }
            }
        }
        Ok(SelectorList(out))
    }

    fn parse_complex(&mut self) -> Result<Selector, SelectorParseError> {
        // Parse left-to-right, then reverse into subject-first order.
        let mut compounds: Vec<(CompoundSelector, Option<Combinator>)> = Vec::new();
        let first = self.parse_compound()?;
        compounds.push((first, None));

        loop {
            let had_ws = self.has_ws();
            self.skip_ws();
            let comb = match self.peek() {
                Some(Token::Delim('>')) => {
                    self.i += 1;
                    Some(Combinator::Child)
                }
                Some(Token::Delim('+')) => {
                    self.i += 1;
                    Some(Combinator::NextSibling)
                }
                Some(Token::Delim('~')) => {
                    self.i += 1;
                    Some(Combinator::LaterSibling)
                }
                Some(Token::Comma) | None => break,
                Some(_) if had_ws => Some(Combinator::Descendant),
                Some(other) => {
                    return Err(SelectorParseError(format!(
                        "unexpected token after compound: {other:?}"
                    )));
                }
            };
            self.skip_ws();
            let next = self.parse_compound()?;
            let prev_len = compounds.len();
            compounds[prev_len - 1].1 = comb; // combinator links prev->next
            compounds.push((next, None));
        }

        // reverse to subject-first; each part keeps the combinator that links it
        // to the compound to its *left* (i.e. the previous one in reversed list).
        let mut parts: Vec<(CompoundSelector, Option<Combinator>)> = Vec::new();
        for k in (0..compounds.len()).rev() {
            let comb = if k == 0 { None } else { compounds[k - 1].1 };
            parts.push((compounds[k].0.clone(), comb));
        }

        let mut spec = Specificity::default();
        let mut pe = None;
        for (c, _) in &parts {
            accumulate_specificity(c, &mut spec, &mut pe);
        }
        Ok(Selector {
            complex: ComplexSelector { parts },
            specificity: spec,
            has_pseudo_element: pe,
        })
    }

    fn parse_compound(&mut self) -> Result<CompoundSelector, SelectorParseError> {
        let mut simples = Vec::new();
        // optional type / universal / nesting
        match self.peek() {
            Some(Token::Ident(n)) => {
                simples.push(SimpleSelector::Type(n.to_string().to_ascii_lowercase()));
                self.i += 1;
            }
            Some(Token::Delim('*')) => {
                simples.push(SimpleSelector::Universal);
                self.i += 1;
            }
            Some(Token::Delim('&')) => {
                simples.push(SimpleSelector::Nesting);
                self.i += 1;
            }
            _ => {}
        }
        loop {
            match self.peek() {
                Some(Token::Delim('&')) => {
                    simples.push(SimpleSelector::Nesting);
                    self.i += 1;
                }
                Some(Token::Hash { name, id_like }) => {
                    // `#123` / `#-1` are hashes, not identifiers (ADR-0125)
                    if !id_like {
                        return Err(SelectorParseError(format!(
                            "`#{name}` isn't a valid ID selector"
                        )));
                    }
                    simples.push(SimpleSelector::Id(name.to_string()));
                    self.i += 1;
                }
                Some(Token::Delim('.')) => {
                    self.i += 1;
                    match self.bump() {
                        Some(Token::Ident(n)) => simples.push(SimpleSelector::Class(n.to_string())),
                        other => {
                            return Err(SelectorParseError(format!(
                                "expected class name, got {other:?}"
                            )));
                        }
                    }
                }
                Some(Token::LBracket) => {
                    self.i += 1;
                    simples.push(self.parse_attr()?);
                }
                Some(Token::Colon) => {
                    self.i += 1;
                    let double = matches!(self.peek(), Some(Token::Colon));
                    if double {
                        self.i += 1;
                        match self.bump() {
                            Some(Token::Ident(n)) => simples.push(SimpleSelector::PseudoElement(
                                n.to_string().to_ascii_lowercase(),
                            )),
                            other => {
                                return Err(SelectorParseError(format!(
                                    "expected pseudo-element, got {other:?}"
                                )));
                            }
                        }
                    } else {
                        simples.push(self.parse_pseudo_class()?);
                    }
                }
                _ => break,
            }
        }
        if simples.is_empty() {
            return Err(SelectorParseError("empty compound selector".into()));
        }
        Ok(CompoundSelector { simples })
    }

    fn parse_attr(&mut self) -> Result<SimpleSelector, SelectorParseError> {
        self.skip_ws();
        let name = match self.bump() {
            Some(Token::Ident(n)) => n.to_string(),
            other => {
                return Err(SelectorParseError(format!(
                    "expected attribute name, got {other:?}"
                )));
            }
        };
        self.skip_ws();
        let op = match self.peek() {
            Some(Token::RBracket) => AttrMatch::Exists,
            Some(Token::Delim('=')) => {
                self.i += 1;
                AttrMatch::Equals(self.parse_attr_value()?)
            }
            Some(Token::Delim(c)) if matches!(c, '~' | '|' | '^' | '$' | '*') => {
                let c = *c;
                self.i += 1;
                match self.bump() {
                    Some(Token::Delim('=')) => {}
                    other => {
                        return Err(SelectorParseError(format!(
                            "expected '=' after '{c}', got {other:?}"
                        )));
                    }
                }
                let v = self.parse_attr_value()?;
                match c {
                    '~' => AttrMatch::Includes(v),
                    '|' => AttrMatch::DashMatch(v),
                    '^' => AttrMatch::Prefix(v),
                    '$' => AttrMatch::Suffix(v),
                    '*' => AttrMatch::Substring(v),
                    _ => unreachable!(),
                }
            }
            other => {
                return Err(SelectorParseError(format!(
                    "unexpected token in attribute selector: {other:?}"
                )));
            }
        };
        self.skip_ws();
        let mut ci = false;
        if let Some(Token::Ident(flag)) = self.peek() {
            if flag.eq_ignore_ascii_case(ident::I) {
                ci = true;
                self.i += 1;
                self.skip_ws();
            } else if flag.eq_ignore_ascii_case(ident::S) {
                self.i += 1;
                self.skip_ws();
            }
        }
        match self.bump() {
            Some(Token::RBracket) => {}
            other => {
                return Err(SelectorParseError(format!(
                    "expected ']' closing attribute selector, got {other:?}"
                )));
            }
        }
        Ok(SimpleSelector::Attr {
            name,
            op,
            case_insensitive: ci,
        })
    }

    fn parse_attr_value(&mut self) -> Result<String, SelectorParseError> {
        self.skip_ws();
        match self.bump() {
            Some(Token::QuotedString(s)) => Ok(s.to_string()),
            Some(Token::Ident(s)) => Ok(s.to_string()),
            Some(Token::Number { value, .. }) => Ok(fmt_num(value)),
            other => Err(SelectorParseError(format!(
                "expected attribute value, got {other:?}"
            ))),
        }
    }

    fn parse_pseudo_class(&mut self) -> Result<SimpleSelector, SelectorParseError> {
        match self.bump() {
            Some(Token::Ident(n)) => {
                let n = n.to_string().to_ascii_lowercase();
                let pc = match n.as_str() {
                    "first-child" => PseudoClass::FirstChild,
                    "last-child" => PseudoClass::LastChild,
                    "only-child" => PseudoClass::OnlyChild,
                    "first-of-type" => PseudoClass::FirstOfType,
                    "last-of-type" => PseudoClass::LastOfType,
                    "only-of-type" => PseudoClass::OnlyOfType,
                    ident::ROOT => PseudoClass::Root,
                    "empty" => PseudoClass::Empty,
                    "enabled" => PseudoClass::Enabled,
                    ident::DISABLED => PseudoClass::Disabled,
                    "read-write" => PseudoClass::ReadWrite,
                    "read-only" | ident::READONLY => PseudoClass::ReadOnly,
                    _ => PseudoClass::State(State::parse(&n)),
                };
                Ok(SimpleSelector::Pseudo(pc))
            }
            Some(Token::Function(n)) => {
                let n = n.to_string().to_ascii_lowercase();
                let pc = match n.as_str() {
                    "nth-child" => PseudoClass::NthChild(self.parse_nth()?),
                    "nth-last-child" => PseudoClass::NthLastChild(self.parse_nth()?),
                    "nth-of-type" => PseudoClass::NthOfType(self.parse_nth()?),
                    "nth-last-of-type" => PseudoClass::NthLastOfType(self.parse_nth()?),
                    "not" => PseudoClass::Not(self.parse_compound_list()?),
                    "is" | "matches" => PseudoClass::Is(self.parse_compound_list()?),
                    "where" => PseudoClass::Where(self.parse_compound_list()?),
                    // `:state(name)` (CSS custom states, ADR-0119): the same
                    // named state as `:name`
                    "state" => PseudoClass::State(State::parse(&self.parse_state_name()?)),
                    ident::DIR => match self.parse_state_name()?.as_str() {
                        ident::RTL => PseudoClass::Dir(true),
                        "ltr" => PseudoClass::Dir(false),
                        other => {
                            return Err(SelectorParseError(format!(
                                "expected `:dir(ltr)` or `:dir(rtl)`, got {other:?}"
                            )));
                        }
                    },
                    other => {
                        // unknown functional pseudo - skip to ')'
                        self.skip_to_rparen();
                        return Ok(SimpleSelector::Pseudo(PseudoClass::State(State::parse(
                            other,
                        ))));
                    }
                };
                Ok(SimpleSelector::Pseudo(pc))
            }
            other => Err(SelectorParseError(format!(
                "expected pseudo-class, got {other:?}"
            ))),
        }
    }

    /// `:state(` already read: the name, then `)`.
    fn parse_state_name(&mut self) -> Result<String, SelectorParseError> {
        let mut name = None;
        loop {
            match self.bump() {
                Some(Token::Whitespace) => {}
                Some(Token::Ident(n)) if name.is_none() => {
                    name = Some(n.to_string().to_ascii_lowercase())
                }
                Some(Token::RParen) => {
                    return name
                        .ok_or_else(|| SelectorParseError("`:state()` needs a name".to_string()));
                }
                other => {
                    return Err(SelectorParseError(format!(
                        "expected `:state(<name>)`, got {other:?}"
                    )));
                }
            }
        }
    }

    fn skip_to_rparen(&mut self) {
        let mut depth = 1;
        while let Some(t) = self.bump() {
            match t {
                Token::LParen | Token::Function(_) => depth += 1,
                Token::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }

    fn parse_compound_list(&mut self) -> Result<Vec<CompoundSelector>, SelectorParseError> {
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            out.push(self.parse_compound()?);
            self.skip_ws();
            match self.bump() {
                Some(Token::Comma) => continue,
                Some(Token::RParen) => break,
                other => {
                    return Err(SelectorParseError(format!(
                        "expected ',' or ')' in pseudo list, got {other:?}"
                    )));
                }
            }
        }
        Ok(out)
    }

    fn parse_nth(&mut self) -> Result<Nth, SelectorParseError> {
        self.skip_ws();
        // forms: odd | even | An+B | n | -n | B
        let mut s = String::new();
        while !matches!(self.peek(), Some(Token::RParen) | None) {
            match self.bump().unwrap() {
                Token::Ident(x) => s.push_str(&x),
                Token::Number { value, .. } => s.push_str(&fmt_num(value)),
                Token::Dimension { value, unit } => {
                    s.push_str(&fmt_num(value));
                    s.push_str(&unit);
                }
                Token::Delim(c) => s.push(c),
                Token::Whitespace => s.push(' '),
                _ => {}
            }
        }
        let _ = self.bump(); // consume ')'
        parse_nth_str(&s).ok_or_else(|| SelectorParseError(format!("bad An+B: {s:?}")))
    }
}

fn parse_nth_str(s: &str) -> Option<Nth> {
    let s = s.trim().to_ascii_lowercase().replace(' ', "");
    match s.as_str() {
        ident::ODD => return Some(Nth { a: 2, b: 1 }),
        ident::EVEN => return Some(Nth { a: 2, b: 0 }),
        _ => {}
    }
    if let Some(idx) = s.find('n') {
        let (a_part, b_part) = s.split_at(idx);
        let a = match a_part {
            "" | "+" => 1,
            "-" => -1,
            x => x.parse().ok()?,
        };
        let b_part = &b_part[1..]; // after 'n'
        let b = if b_part.is_empty() {
            0
        } else {
            b_part.parse().ok()?
        };
        Some(Nth { a, b })
    } else {
        Some(Nth {
            a: 0,
            b: s.parse().ok()?,
        })
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn accumulate_specificity(c: &CompoundSelector, spec: &mut Specificity, pe: &mut Option<String>) {
    for s in &c.simples {
        match s {
            SimpleSelector::Id(_) => spec.a += 1,
            SimpleSelector::Class(_) | SimpleSelector::Attr { .. } => spec.b += 1,
            SimpleSelector::Type(_) => spec.c += 1,
            SimpleSelector::Universal => {}
            // Contributes nothing here -- resolve_nesting adds the parent
            // selector's own specificity separately once it knows which
            // concrete parent selector `&` stands for.
            SimpleSelector::Nesting => {}
            SimpleSelector::PseudoElement(n) => {
                spec.c += 1;
                *pe = Some(n.clone());
            }
            SimpleSelector::Pseudo(p) => match p {
                PseudoClass::Not(list) | PseudoClass::Is(list) => {
                    // contributes the max specificity of its arguments
                    let mut best = Specificity::default();
                    for cc in list {
                        let mut tmp = Specificity::default();
                        let mut tpe = None;
                        accumulate_specificity(cc, &mut tmp, &mut tpe);
                        if tmp > best {
                            best = tmp;
                        }
                    }
                    spec.a += best.a;
                    spec.b += best.b;
                    spec.c += best.c;
                }
                PseudoClass::Where(_) => {}
                _ => spec.b += 1,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Matching
// ---------------------------------------------------------------------------

pub fn matches<E: ElementRef>(sel: &Selector, el: E) -> bool {
    match_complex(&sel.complex.parts, 0, el)
}

/// `sel` selects the `name` pseudo-element (`::before`, `::after`,
/// `::marker`) of `el` (ADR-0180): its pseudo-element is `name`, and the
/// rest of it matches `el`.
pub fn matches_pseudo<E: ElementRef>(sel: &Selector, el: E, name: &str) -> bool {
    if sel.has_pseudo_element.as_deref() != Some(name) {
        return false;
    }
    let Some((subject, comb)) = sel.complex.parts.first() else {
        return false;
    };
    subject
        .simples
        .iter()
        .all(|s| matches!(s, SimpleSelector::PseudoElement(_)) || match_simple(s, el))
        && comb.is_none_or(|c| match_from(&sel.complex.parts, 0, &c, el))
}

// Style sharing may only rule out a positional selector using facts
// common to both subjects. A sibling link is never such a fact.
pub(crate) fn outside_subject_scope<E: ElementRef>(sel: &Selector, el: E) -> bool {
    let parts = &sel.complex.parts;
    match &parts[0].1 {
        Some(c @ (Combinator::Child | Combinator::Descendant)) => !match_from(parts, 0, c, el),
        _ => false,
    }
}

fn match_complex<E: ElementRef>(
    parts: &[(CompoundSelector, Option<Combinator>)],
    idx: usize,
    el: E,
) -> bool {
    let (compound, comb) = &parts[idx];
    if !match_compound(compound, el) {
        return false;
    }
    let Some(comb) = comb else {
        return true; // reached the leftmost compound
    };
    match_from(parts, idx, comb, el)
}

/// The compounds left of `parts[idx]` (which `el` matched), linked to it
/// by `comb`.
fn match_from<E: ElementRef>(
    parts: &[(CompoundSelector, Option<Combinator>)],
    idx: usize,
    comb: &Combinator,
    el: E,
) -> bool {
    match comb {
        Combinator::Child => {
            if let Some(p) = el.parent() {
                match_complex(parts, idx + 1, p)
            } else {
                false
            }
        }
        Combinator::Descendant => {
            let mut cur = el.parent();
            while let Some(a) = cur {
                if match_complex(parts, idx + 1, a) {
                    return true;
                }
                cur = a.parent();
            }
            false
        }
        Combinator::NextSibling => {
            if let Some(s) = el.prev_sibling_element() {
                match_complex(parts, idx + 1, s)
            } else {
                false
            }
        }
        Combinator::LaterSibling => {
            let mut cur = el.prev_sibling_element();
            while let Some(s) = cur {
                if match_complex(parts, idx + 1, s) {
                    return true;
                }
                cur = s.prev_sibling_element();
            }
            false
        }
    }
}

fn match_compound<E: ElementRef>(c: &CompoundSelector, el: E) -> bool {
    c.simples.iter().all(|s| match_simple(s, el))
}

fn match_simple<E: ElementRef>(s: &SimpleSelector, el: E) -> bool {
    match s {
        SimpleSelector::Universal => true,
        SimpleSelector::Type(n) => el.has_local_name(n),
        SimpleSelector::Id(id) => el.has_id(id),
        SimpleSelector::Class(cl) => el.has_class(cl),
        SimpleSelector::PseudoElement(_) => false,
        SimpleSelector::Attr {
            name,
            op,
            case_insensitive,
        } => match_attr(el, name, op, *case_insensitive),
        SimpleSelector::Pseudo(p) => match_pseudo(p, el),
        // `resolve_nesting` replaces every `&` before a rule is ever matched;
        // seeing one live means nesting was used with no parent to resolve
        // against (e.g. at the top level of a stylesheet) -- fail closed.
        SimpleSelector::Nesting => false,
    }
}

fn match_attr<E: ElementRef>(el: E, name: &str, op: &AttrMatch, ci: bool) -> bool {
    // `[attr]` - the common case - needs no value, only presence.
    if matches!(op, AttrMatch::Exists) {
        return el.has_attr(name);
    }
    el.attr_matches(name, &mut |val| match_attr_value(val, op, ci))
}

fn match_attr_value(val: &str, op: &AttrMatch, ci: bool) -> bool {
    let hay: std::borrow::Cow<'_, str> = if ci {
        val.to_ascii_lowercase().into()
    } else {
        val.into()
    };
    fn cmp(needle: &str, ci: bool) -> std::borrow::Cow<'_, str> {
        if ci {
            std::borrow::Cow::Owned(needle.to_ascii_lowercase())
        } else {
            std::borrow::Cow::Borrowed(needle)
        }
    }
    match op {
        AttrMatch::Exists => true,
        AttrMatch::Equals(v) => hay == cmp(v, ci),
        AttrMatch::Includes(v) => {
            let n = cmp(v, ci);
            !n.is_empty() && hay.split_ascii_whitespace().any(|p| p == n)
        }
        AttrMatch::DashMatch(v) => {
            let n = cmp(v, ci);
            hay == n
                || hay
                    .strip_prefix(n.as_ref())
                    .is_some_and(|s| s.starts_with('-'))
        }
        AttrMatch::Prefix(v) => {
            let n = cmp(v, ci);
            !n.is_empty() && hay.starts_with(n.as_ref())
        }
        AttrMatch::Suffix(v) => {
            let n = cmp(v, ci);
            !n.is_empty() && hay.ends_with(n.as_ref())
        }
        AttrMatch::Substring(v) => {
            let n = cmp(v, ci);
            !n.is_empty() && hay.contains(n.as_ref())
        }
    }
}

/// The elements HTML's `disabled` attribute applies to - the ones
/// `:enabled` / `:disabled` speak about.
fn is_form_control<E: ElementRef>(el: E) -> bool {
    [
        ident::BUTTON,
        ident::INPUT,
        ident::SELECT,
        ident::TEXTAREA,
        ident::OPTGROUP,
        ident::OPTION,
        ident::FIELDSET,
    ]
    .iter()
    .any(|t| el.has_local_name(t))
}

/// `:disabled`: a form control with the `disabled` attribute or inside a
/// `<fieldset disabled>` (but not in its first `<legend>`), as in HTML
/// (ADR-0113, ADR-0118); or any element a host or behavior put in the
/// `disabled` state.
fn is_disabled<E: ElementRef>(el: E) -> bool {
    el.has_state(&State::Known(StateKind::Disabled))
        || ((is_form_control(el) || el.is_disabled_scope())
            && (el.has_attr(ident::DISABLED) || in_disabled_ancestor(el)))
}

/// Inside a `<fieldset disabled>` (outside its first `<legend>`) or a
/// disabled scope host with `disabled` (ADR-0134), or an option in a disabled
/// optgroup (ADR-0293).
fn in_disabled_ancestor<E: ElementRef>(el: E) -> bool {
    let mut child = el;
    while let Some(p) = child.parent() {
        if p.has_attr(ident::DISABLED)
            && ((p.has_local_name(ident::FIELDSET) && !is_first_legend(child))
                || (el.has_local_name(ident::OPTION) && p.has_local_name(ident::OPTGROUP))
                || p.is_disabled_scope())
        {
            return true;
        }
        child = p;
    }
    false
}

fn is_first_legend<E: ElementRef>(el: E) -> bool {
    if !el.has_local_name(ident::LEGEND) {
        return false;
    }
    let mut prev = el.prev_sibling_element();
    while let Some(p) = prev {
        if p.has_local_name(ident::LEGEND) {
            return false;
        }
        prev = p.prev_sibling_element();
    }
    true
}

/// `:read-write` (ADR-0117): a text field the user can edit - an
/// `<input>` of a text-like type or a `<textarea>`, without `readonly`,
/// not `:disabled`, and not put in the `readonly` state by a host or a
/// behavior. Every other element is `:read-only`, as in HTML.
fn is_read_write<E: ElementRef>(el: E) -> bool {
    let field = el.has_local_name(ident::TEXTAREA)
        || (el.has_local_name(ident::INPUT)
            && (!el.has_attr(ident::TYPE)
                || el.attr_matches(ident::TYPE, &mut |t| {
                    [
                        ident::TEXT,
                        ident::SEARCH,
                        ident::URL,
                        ident::TEL,
                        ident::EMAIL,
                        ident::PASSWORD,
                        ident::NUMBER,
                        ident::DATE,
                        ident::MONTH,
                        ident::WEEK,
                        ident::TIME,
                        ident::DATETIME_LOCAL,
                    ]
                    .iter()
                    .any(|k| t.eq_ignore_ascii_case(k))
                })));
    field
        && !el.has_attr(ident::READONLY)
        && !el.has_state(&State::Known(StateKind::ReadOnly))
        && !is_disabled(el)
}

fn match_pseudo<E: ElementRef>(p: &PseudoClass, el: E) -> bool {
    match p {
        PseudoClass::State(state) => el.has_state(state),
        PseudoClass::Enabled => is_form_control(el) && !is_disabled(el),
        PseudoClass::Disabled => is_disabled(el),
        PseudoClass::ReadWrite => is_read_write(el),
        PseudoClass::ReadOnly => !is_read_write(el),
        PseudoClass::Root => el.is_root(),
        PseudoClass::Dir(rtl) => {
            let mut e = Some(el);
            let mut found = None;
            while let Some(x) = e {
                match x
                    .attr(ident::DIR)
                    .map(|d| d.trim().to_ascii_lowercase())
                    .as_deref()
                {
                    Some(ident::RTL) => found = Some(true),
                    Some("ltr") => found = Some(false),
                    _ => {}
                }
                if found.is_some() {
                    break;
                }
                e = x.parent();
            }
            found.unwrap_or(false) == *rtl
        }
        PseudoClass::Empty => el.is_empty_element(),
        PseudoClass::FirstChild => el.nth_child_index() == 1,
        PseudoClass::LastChild => el.nth_child_index() == el.sibling_element_count(),
        PseudoClass::OnlyChild => el.sibling_element_count() == 1,
        PseudoClass::FirstOfType => el.nth_of_type_index() == 1,
        PseudoClass::LastOfType => el.nth_of_type_index() == el.same_type_sibling_count(),
        PseudoClass::OnlyOfType => el.same_type_sibling_count() == 1,
        PseudoClass::NthChild(nth) => nth.matches(el.nth_child_index()),
        PseudoClass::NthLastChild(nth) => {
            let from_end = el.sibling_element_count() + 1 - el.nth_child_index();
            nth.matches(from_end)
        }
        PseudoClass::NthOfType(nth) => nth.matches(el.nth_of_type_index()),
        PseudoClass::NthLastOfType(nth) => {
            let from_end = el.same_type_sibling_count() + 1 - el.nth_of_type_index();
            nth.matches(from_end)
        }
        PseudoClass::Not(list) => !list.iter().any(|c| match_compound(c, el)),
        PseudoClass::Is(list) | PseudoClass::Where(list) => {
            list.iter().any(|c| match_compound(c, el))
        }
    }
}

#[cfg(test)]
mod tests;
