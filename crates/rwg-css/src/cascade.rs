//! The cascade: match rules, order declarations, apply to a [`ComputedStyle`].
//!
//! [`Stylist::compute`] holds the loaded stylesheets and answers "what is the
//! computed style of this element". Per element it does a **linear scan** of
//! every rule (`rule.match(el)`), gathers the matching declarations with a
//! priority key (origin / `!important` layer, then specificity, then source
//! order), sorts, and applies them onto a style inherited from the parent.
//! There is no rule index - a bucket-by-key-compound index is a possible
//! later cut, but the bigger win, **sibling style sharing**, is done in the
//! engine, informed by [`Stylist::style_sharing`] (which scans the selectors
//! once for position-dependent rules - see [`StyleSharing`] and ADR-0029).
//!
//! The `ComputedStyle` this produces is a value type; the engine deduplicates
//! identical results into a shared `Rc` pool (ADR-0027). Hand-rolled, no
//! third-party tokenizer / selector crate (ADR-0005 / ADR-0016).
//!
//! v1 limitations (tracked in `../../docs/progress.md`):
//! * `var()` works in every property: a declaration using it is kept as
//!   `Setter::Pending` and parsed once the element's custom properties are
//!   known (ADR-0073); an unresolved one without a fallback is dropped.
//! * `@media` is evaluated against a tiny feature set ([`MediaContext`]).
//! * cascade layers / `@layer`, container queries, `revert-layer` unsupported.

use rwg_value::names::ident;
use smallvec::SmallVec;

use crate::Origin;
use crate::functions::{CssFunction, CssFunctionError, CssFunctionRegistry};
use crate::parser::{ContainerQuery, MediaQuery, StyleRule, Stylesheet};
use crate::properties::{AlignKind, ComputedStyle, LineHeight, LonghandDecl, Setter, Side};
use crate::selector::{
    Combinator, CompoundSelector, ElementRef, IndexKey, PseudoClass, Selector, SimpleSelector,
    matches as selector_matches,
};
use crate::values::{LengthValue, ResolveCtx};

/// The environment `@media` queries are evaluated against.
#[derive(Clone, Copy, Debug)]
pub struct MediaContext {
    pub viewport_w: f32,
    pub viewport_h: f32,
    pub device_pixel_ratio: f32,
    pub dark: bool,
    /// `prefers-reduced-motion: reduce` (ADR-0114)
    pub reduced_motion: bool,
    /// `hover: hover` - the primary pointer can hover (a mouse)
    pub hover: bool,
    /// `pointer: fine` - the primary pointer is precise (a mouse), not a
    /// finger
    pub fine_pointer: bool,
}

impl Default for MediaContext {
    fn default() -> Self {
        MediaContext {
            viewport_w: 1024.0,
            viewport_h: 768.0,
            device_pixel_ratio: 1.0,
            dark: false,
            reduced_motion: false,
            hover: true,
            fine_pointer: true,
        }
    }
}

/// Which elements are unsafe to share a computed style with an identical
/// previous sibling (see [`Stylist::style_sharing`] and the engine's
/// sibling-style-sharing fast path, ADR-0027 / ADR-0029).
///
/// A rule makes an element position-dependent when its **key compound** (the
/// rightmost one - the subject) contains a structural pseudo
/// (`:nth-child`, `:first-of-type`, `:only-child`, `:empty`, ...) or is linked to
/// the rest by a sibling combinator (`+` / `~`). `.class`, `[attr=v]`, `#id`,
/// `:hover`, tag, and descendant/child combinators are all safe: two adjacent
/// siblings with the same tag / attributes / state and the same ancestors match
/// those identically.
#[derive(Clone, Debug, Default)]
pub struct StyleSharing {
    /// a position-dependent rule with no tag in its key compound (`:nth-child(2n)`,
    /// `* + *`) - no element can share
    pub block_all: bool,
    /// tag names whose key compound is position-dependent (`li:nth-child(2n)`)
    pub blocked_tags: std::collections::HashSet<String>,
}

impl StyleSharing {
    pub fn allows(&self, tag: &str) -> bool {
        !self.block_all && !self.blocked_tags.contains(tag)
    }
}

#[derive(Default)]
struct SharingRules {
    subject: StyleSharing,
    parent: StyleSharing,
    positional: SmallVec<[Positional; 2]>,
}

struct Positional {
    tag: byteyarn::Yarn,
    // Sheet, rule and selector indices. Rebuilt with the sheet set.
    // None means there is no common ancestor condition to check.
    scope: Option<(usize, usize, usize)>,
}

// The scope check is an optimization. For a sheet with many positional
// selectors use the conservative tag filter alone.
const MAX_POSITIONAL: usize = 16;

/// Holds the ordered stylesheets and answers "what is the computed style of this
/// element". Rebuilt (or incrementally patched) when sheets change.
pub struct Stylist {
    /// shared, never copied: the UA sheet is one per thread, a document's
    /// author sheets survive a stylist rebuild as is (ADR-0076)
    sheets: Vec<(Origin, std::rc::Rc<Stylesheet>)>,
    pub media: MediaContext,
    pub root_font_size: f32,
    /// built-ins + host-registered; shared with the parser while a deferred
    /// declaration is expanded (ADR-0075)
    functions: std::rc::Rc<CssFunctionRegistry>,
    /// what `sys-color()` reads (ADR-0257): the native theme's light
    /// colours until the document sets its own
    palette: std::rc::Rc<std::cell::RefCell<crate::system_colors::SystemColors>>,
    /// the palette's number in [`EXPANDED`]'s keys: equal palettes, one
    /// number, so every document of a thread shares the expansions
    palette_id: u32,
    diagnostics: rwg_diagnostics::Diagnostics,
    /// derived from `sheets`; recomputed lazily, cleared on any sheet change
    sharing: std::cell::OnceCell<SharingRules>,
    /// derived from `sheets`; recomputed lazily, cleared on any sheet change
    /// (ADR-0054) - see [`Self::has_container_queries`].
    container_queries: std::cell::OnceCell<bool>,
    /// `@keyframes` by name, the last definition winning; derived from
    /// `sheets` like the two above (ADR-0097)
    keyframes: std::cell::OnceCell<
        std::collections::HashMap<String, std::rc::Rc<crate::animation::Keyframes>>,
    >,
    /// any `@starting-style` rule loaded; derived like the ones above
    /// (ADR-0108)
    starting_rules: std::cell::OnceCell<bool>,
    /// Compound selector keys that can observe a hover transition.
    hover_keys: std::cell::OnceCell<Box<PseudoOwners>>,
    order_keys: std::cell::OnceCell<Box<PseudoOwners>>,
    /// every named state a selector tests (`:name`, `:state(name)`),
    /// derived like the ones above (ADR-0133)
    used_states: std::cell::OnceCell<std::collections::HashSet<crate::state::State>>,
    /// every pseudo-element a selector names (`before`, `after`, ...),
    /// derived like the ones above (ADR-0180)
    used_pseudos: std::cell::OnceCell<Vec<String>>,
    /// the owners a `::before` / `::after` rule can select, by key,
    /// derived like the ones above (ADR-0266)
    pseudo_owners: std::cell::OnceCell<PseudoOwners>,
    /// computing a starting style: `@starting-style` rules apply too
    starting: std::cell::Cell<bool>,
    // Sticky until sheets are rebuilt. A scoped restyle cannot establish
    // that the last viewport-dependent value disappeared elsewhere.
    viewport_units: std::cell::Cell<bool>,
    has_media: bool,
    sibling_combinators: bool,
}

impl Stylist {
    pub fn new() -> Self {
        // `sys-color()` (ADR-0257) is this stylist's, never the standard
        // registry's the sheets are parsed with: a declaration calling it
        // is always deferred to the cascade, where it reads the palette
        // current then
        let palette = std::rc::Rc::new(std::cell::RefCell::new(crate::ua::default_system_colors(
            false,
        )));
        let mut functions = CssFunctionRegistry::new_standard();
        let _ = functions.register(
            crate::system_colors::FUNCTION,
            crate::system_colors::SysColor(palette.clone()),
        );
        Stylist {
            sheets: Vec::new(),
            media: MediaContext::default(),
            root_font_size: crate::properties::INITIAL_FONT_SIZE,
            functions: std::rc::Rc::new(functions),
            palette,
            palette_id: palette_id(&crate::ua::default_system_colors(false)),
            diagnostics: rwg_diagnostics::Diagnostics::default(),
            sharing: std::cell::OnceCell::new(),
            container_queries: std::cell::OnceCell::new(),
            keyframes: std::cell::OnceCell::new(),
            starting_rules: std::cell::OnceCell::new(),
            hover_keys: std::cell::OnceCell::new(),
            order_keys: std::cell::OnceCell::new(),
            used_states: std::cell::OnceCell::new(),
            used_pseudos: std::cell::OnceCell::new(),
            pseudo_owners: std::cell::OnceCell::new(),
            starting: std::cell::Cell::new(false),
            viewport_units: std::cell::Cell::new(false),
            has_media: false,
            sibling_combinators: false,
        }
    }

    /// Route this stylist's own diagnostics (currently: unresolved `var()`
    /// references during cascade) through `diagnostics` instead of the
    /// default stderr sink. `rwg-engine`'s `Document` calls this with its
    /// own shared handle so a host's sink swap covers CSS too.
    pub fn set_diagnostics(&mut self, diagnostics: rwg_diagnostics::Diagnostics) {
        self.diagnostics = diagnostics;
    }

    /// A stylist pre-loaded with the engine's user-agent stylesheet
    /// ([`crate::ua::UA_CSS`]).
    pub fn with_ua() -> Self {
        let mut s = Self::new();
        s.add_shared_sheet(Origin::UserAgent, crate::ua::shared_sheet());
        s
    }

    /// A stylist pre-loaded with `theme`'s UA sheet and its light system
    /// colours (ADR-0256) - the platform's if this build lacks it.
    pub fn with_ua_theme(theme: crate::ua::Theme) -> Self {
        let mut s = Self::new();
        s.add_shared_sheet(Origin::UserAgent, crate::ua::shared_sheet_for(theme));
        s.set_system_colors(crate::ua::default_system_colors_for(theme, false));
        s
    }

    pub fn add_sheet(&mut self, origin: Origin, sheet: Stylesheet) {
        self.add_shared_sheet(origin, std::rc::Rc::new(sheet));
    }

    /// [`Self::add_sheet`] for a sheet other stylists may hold too.
    pub fn add_shared_sheet(&mut self, origin: Origin, sheet: std::rc::Rc<Stylesheet>) {
        self.has_media |= sheet.rules.iter().any(|rule| rule.media.is_some());
        self.sibling_combinators |= sheet.rules.iter().any(|r| {
            r.selectors.0.iter().any(|s| {
                s.complex.parts.iter().any(|(_, link)| {
                    matches!(
                        link,
                        Some(Combinator::NextSibling | Combinator::LaterSibling)
                    )
                })
            })
        });
        self.sheets.push((origin, sheet));
        self.sharing = std::cell::OnceCell::new();
        self.container_queries = std::cell::OnceCell::new();
        self.keyframes = std::cell::OnceCell::new();
        self.starting_rules = std::cell::OnceCell::new();
        self.hover_keys.take();
        self.order_keys.take();
        self.used_states = std::cell::OnceCell::new();
        self.used_pseudos = std::cell::OnceCell::new();
        self.pseudo_owners = std::cell::OnceCell::new();
    }

    /// Whether any loaded selector names the pseudo-element `name`
    /// (`before`, `after`, `marker`; ADR-0180). Without one, an element's
    /// pseudo-elements needn't be computed at all.
    pub fn uses_pseudo(&self, name: &str) -> bool {
        self.used_pseudos
            .get_or_init(|| {
                let mut out: Vec<String> = Vec::new();
                for (_, sheet) in &self.sheets {
                    for rule in &sheet.rules {
                        for sel in &rule.selectors.0 {
                            if let Some(pe) = &sel.has_pseudo_element
                                && !out.contains(pe)
                            {
                                out.push(pe.clone());
                            }
                        }
                    }
                }
                out
            })
            .iter()
            .any(|n| n == name)
    }

    /// Whether a `::before` / `::after` rule may select a pseudo-element of
    /// `el` (ADR-0266): `el` has the id, a class or the tag some such
    /// rule's subject is filed under, or one isn't filed under any. Asked
    /// once per element per restyle, before computing either - a UA
    /// `q::before` mustn't make every element of every page cascade two.
    pub fn may_have_pseudo<E: ElementRef>(&self, el: E) -> bool {
        let owners = self.pseudo_owners.get_or_init(|| {
            let mut o = PseudoOwners::default();
            for (_, sheet) in &self.sheets {
                for rule in &sheet.rules {
                    for sel in &rule.selectors.0 {
                        // the ones a box is made from (`::selection` is a
                        // control's to paint, and has no subject key)
                        if matches!(sel.has_pseudo_element.as_deref(), Some("before" | "after")) {
                            o.add(sel.complex.parts.first().map(|(c, _)| &c.simples[..]));
                        }
                    }
                }
            }
            o
        });
        owners.may_match(el)
    }

    /// Conservative filter for pointer transitions on ancestors. A compound
    /// testing hover must also match its direct type, id and class tests.
    /// Never require a key from inside a negation or alternative.
    pub fn may_match_hover(&self, element: impl ElementRef) -> bool {
        fn tests_hover(c: &CompoundSelector) -> bool {
            use crate::state::{State, StateKind};
            c.simples.iter().any(|simple| match simple {
                SimpleSelector::Pseudo(PseudoClass::State(State::Known(StateKind::Hover))) => true,
                SimpleSelector::Pseudo(
                    PseudoClass::Not(list) | PseudoClass::Where(list) | PseudoClass::Is(list),
                ) => list.iter().any(tests_hover),
                _ => false,
            })
        }
        let keys = self.hover_keys.get_or_init(|| {
            let mut keys = Box::<PseudoOwners>::default();
            for (_, sheet) in &self.sheets {
                for rule in &sheet.rules {
                    for selector in &rule.selectors.0 {
                        for (compound, _) in &selector.complex.parts {
                            if tests_hover(compound) {
                                keys.add(Some(&compound.simples));
                            }
                        }
                    }
                }
            }
            keys
        });
        keys.may_match(element)
    }

    /// Can an element changing sibling position affect any selector?
    /// Include ancestor compounds (e.g. `li:first-child span`) and the
    /// right side of every sibling link. The caller checks all siblings,
    /// including the ones that stayed in place. Unknown keys match all.
    pub fn may_depend_on_order(&self, element: impl ElementRef) -> bool {
        self.order_keys
            .get_or_init(|| {
                let mut keys = Box::<PseudoOwners>::default();
                for (_, sheet) in &self.sheets {
                    for rule in &sheet.rules {
                        for selector in &rule.selectors.0 {
                            for (compound, link) in &selector.complex.parts {
                                if compound_is_structural(compound)
                                    || matches!(
                                        link,
                                        Some(Combinator::NextSibling | Combinator::LaterSibling)
                                    )
                                {
                                    keys.add(Some(&compound.simples));
                                }
                            }
                        }
                    }
                }
                keys
            })
            .may_match(element)
    }

    /// Whether any loaded selector tests `state` (`:name` or
    /// `:state(name)`, also inside `:is()` / `:where()` / `:not()`). A
    /// state no rule tests needn't be set at all: the engine skips the
    /// document-wide restyle of `:accesskeys` then (ADR-0133).
    pub fn uses_state(&self, state: impl Into<crate::state::State>) -> bool {
        let state = state.into();
        self.used_states
            .get_or_init(|| {
                fn compound(
                    c: &crate::selector::CompoundSelector,
                    out: &mut std::collections::HashSet<crate::state::State>,
                ) {
                    use crate::selector::{PseudoClass, SimpleSelector};
                    use crate::state::{State, StateKind};
                    for s in &c.simples {
                        match s {
                            SimpleSelector::Pseudo(PseudoClass::State(n)) => {
                                out.insert(n.clone());
                            }
                            // computed, but they test these states too
                            SimpleSelector::Pseudo(PseudoClass::Disabled) => {
                                out.insert(State::Known(StateKind::Disabled));
                            }
                            SimpleSelector::Pseudo(
                                PseudoClass::ReadOnly | PseudoClass::ReadWrite,
                            ) => {
                                out.insert(State::Known(StateKind::ReadOnly));
                            }
                            SimpleSelector::Pseudo(
                                PseudoClass::Not(list)
                                | PseudoClass::Is(list)
                                | PseudoClass::Where(list),
                            ) => {
                                for c in list {
                                    compound(c, out);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let mut out = std::collections::HashSet::new();
                for (_, sheet) in &self.sheets {
                    for rule in &sheet.rules {
                        for sel in &rule.selectors.0 {
                            for (c, _) in &sel.complex.parts {
                                compound(c, &mut out);
                            }
                        }
                    }
                }
                out
            })
            .contains(&state)
    }

    /// Whether any loaded sheet has an `@starting-style` rule - without
    /// one, an appearing element has no starting style (ADR-0108).
    pub fn has_starting_style(&self) -> bool {
        *self.starting_rules.get_or_init(|| {
            self.sheets
                .iter()
                .any(|(_, sheet)| sheet.rules.iter().any(|r| r.starting))
        })
    }

    /// Run `f` with `@starting-style` rules applying: what [`Self::compute`]
    /// gives inside is the starting style (ADR-0108).
    pub fn with_starting_style<T>(&self, f: impl FnOnce() -> T) -> T {
        self.starting.set(true);
        let out = f();
        self.starting.set(false);
        out
    }

    /// The `@keyframes` rule named `name` (case-sensitive, as CSS names
    /// are), the last one in sheet order winning (ADR-0097).
    pub fn keyframes(&self, name: &str) -> Option<std::rc::Rc<crate::animation::Keyframes>> {
        self.keyframes
            .get_or_init(|| {
                let mut map = std::collections::HashMap::new();
                for (_, sheet) in &self.sheets {
                    for (kw, prelude, body) in &sheet.at_rules {
                        let kw = kw.to_ascii_lowercase();
                        if kw != "keyframes" && kw != "-webkit-keyframes" {
                            continue;
                        }
                        let name = prelude.trim().trim_matches(['"', '\'']).to_string();
                        if let Some(k) = crate::animation::parse_keyframes(body) {
                            map.insert(name, std::rc::Rc::new(k));
                        }
                    }
                }
                map
            })
            .get(name)
            .cloned()
    }

    /// A keyframe's declarations laid over an element's computed `base`,
    /// as the cascade lays an element's own: custom properties, then
    /// `font-size` (em against `parent_font_size`), then the rest, `var()`
    /// expanded (ADR-0097). A `min()` / `max()` expression isn't kept (its
    /// length doesn't interpolate anyway).
    pub fn apply_keyframe(
        &self,
        base: &ComputedStyle,
        parent_font_size: f32,
        decls: &[crate::properties::LonghandDecl],
    ) -> ComputedStyle {
        let mut style = base.clone();
        crate::calc::begin_exprs();
        for d in decls {
            if matches!(d.setter, Setter::Custom(..)) {
                apply_setter(&mut style, &d.setter, parent_font_size, self.root_font_size);
            }
        }
        for d in decls {
            let lv = match &d.setter {
                Setter::FontSize(lv) => Some(*lv),
                Setter::Pending(name, v) if name == "font-size" || name == "font" => {
                    let ctx = self.resolve_ctx(parent_font_size, None);
                    self.expand_pending(name, v, style.custom.as_slice(), ctx)
                        .iter()
                        .find_map(|e| match &e.setter {
                            Setter::FontSize(lv) => Some(*lv),
                            _ => None,
                        })
                }
                _ => None,
            };
            if let Some(px) = lv.and_then(|lv| {
                self.resolve_font_size(lv, &self.resolve_ctx(parent_font_size, None))
            }) {
                style.font_size = px.max(1.0);
            }
        }
        let fs = style.font_size;
        for d in decls {
            #[cfg(feature = "tree")]
            if !valid_tree_setter(&d.setter, &self.diagnostics) {
                continue;
            }
            match &d.setter {
                Setter::FontSize(_) | Setter::Custom(..) => {}
                Setter::Pending(name, v) => {
                    let ctx = ResolveCtx {
                        percent_basis: f32::NAN,
                        ..self.resolve_ctx(fs, None)
                    };
                    for e in self
                        .expand_pending(name, v, style.custom.as_slice(), ctx)
                        .iter()
                    {
                        #[cfg(feature = "tree")]
                        if !valid_tree_setter(&e.setter, &self.diagnostics) {
                            continue;
                        }
                        if !matches!(e.setter, Setter::FontSize(_)) {
                            apply_setter(&mut style, &e.setter, fs, self.root_font_size);
                        }
                    }
                }
                s => apply_setter(&mut style, s, fs, self.root_font_size),
            }
        }
        resolve_vars_in_raw(&mut style, &self.diagnostics);
        let _ = crate::calc::take_exprs();
        style
    }

    /// Register a document-local CSS function. Registration is intentionally
    /// UI-thread owned: implementations may capture `Rc` application state.
    /// Built-in names cannot be replaced.
    pub fn register_css_function(
        &mut self,
        name: impl Into<String>,
        function: impl CssFunction + 'static,
    ) -> Result<(), CssFunctionError> {
        std::rc::Rc::make_mut(&mut self.functions).register(name, function)
    }

    /// Look in `shared` for a function this stylist's own registry doesn't
    /// have: the host's (ADR-0213). Kept by [`Self::share_css_functions`].
    pub fn set_shared_css_functions(&mut self, shared: crate::functions::SharedCssFunctions) {
        std::rc::Rc::make_mut(&mut self.functions).set_shared(Some(shared));
    }

    /// The colours `sys-color()` and the system colour keywords give
    /// (ADR-0257); whether they changed (then every style must be
    /// computed again).
    pub fn set_system_colors(&mut self, colors: crate::system_colors::SystemColors) -> bool {
        if *self.palette.borrow() == colors {
            return false;
        }
        self.palette_id = palette_id(&colors);
        *self.palette.borrow_mut() = colors;
        true
    }

    /// The registry used by this stylist's value evaluator.
    pub fn css_functions(&self) -> &CssFunctionRegistry {
        &self.functions
    }

    /// Take over `from`'s functions (built-ins plus whatever a host
    /// registered) - for a stylist rebuilt in place of `from`. Shares, never
    /// copies, the registry.
    pub fn share_css_functions(&mut self, from: &Stylist) {
        self.functions = std::rc::Rc::clone(&from.functions);
        // its `sys-color()` reads `from`'s palette
        self.palette = std::rc::Rc::clone(&from.palette);
    }

    pub fn clear(&mut self) {
        self.sheets.clear();
        self.has_media = false;
        self.sibling_combinators = false;
        self.viewport_units.set(false);
        self.sharing = std::cell::OnceCell::new();
        self.container_queries = std::cell::OnceCell::new();
        self.keyframes = std::cell::OnceCell::new();
        self.starting_rules = std::cell::OnceCell::new();
        self.hover_keys.take();
        self.order_keys.take();
        self.used_states = std::cell::OnceCell::new();
        self.used_pseudos = std::cell::OnceCell::new();
        self.pseudo_owners = std::cell::OnceCell::new();
    }

    /// Does any loaded stylesheet make `@container`/`cq*` length units
    /// possibly-live (ADR-0054) - an `@container` rule, or *any*
    /// `container-type` declaration (without one, `cq*` units have no
    /// eligible container anywhere and are already stably zero from the
    /// first layout, needing no follow-up pass to "converge")? A host pumps
    /// this once per frame to decide whether it's even worth checking
    /// whether a container's box changed size - false for the overwhelming
    /// majority of documents that never touch the feature, at the cost of
    /// one cached bool read.
    pub fn has_container_queries(&self) -> bool {
        *self.container_queries.get_or_init(|| {
            self.sheets.iter().any(|(_, sheet)| {
                sheet.rules.iter().any(|rule| {
                    rule.container.is_some()
                        || rule.decls.iter().any(|d| {
                            matches!(d.setter, Setter::ContainerType(t) if t != crate::properties::ContainerType::Normal)
                        })
                })
            })
        })
    }

    /// Can an edit affect a sibling's subtree? Check every link, including
    /// the one between ancestors in e.g. `.active + div span` (ADR-0349).
    pub fn has_sibling_combinators(&self) -> bool {
        self.sibling_combinators
    }

    /// Which elements may reuse an identical previous sibling's computed style
    /// (see [`StyleSharing`]). Derived from all loaded selectors; cached until
    /// the sheet set changes.
    pub fn style_sharing(&self) -> &StyleSharing {
        &self.sharing_rules().subject
    }

    /// Whether a selector can distinguish two otherwise identical sibling
    /// parents by position when matching their children. Once the subject
    /// passes the sibling check, only the next compound can visit a parent:
    /// another ancestor step reaches the shared grandparent or above.
    pub fn parent_style_sharing(&self) -> &StyleSharing {
        &self.sharing_rules().parent
    }

    /// Can an otherwise identical sibling reuse a style in this scope?
    /// A selector such as `ol > li:nth-child(odd)` cannot distinguish
    /// children of a `ul`. Never skip a positional rule on the basis of the
    /// subject's own position, which can differ between the two nodes.
    /// `tag` is the lowercase local name of `el`.
    pub fn can_share_style(&self, tag: &str, el: impl ElementRef) -> bool {
        let rules = self.sharing_rules();
        if rules.subject.allows(tag) {
            return true;
        }
        if rules.subject.block_all || rules.positional.len() > MAX_POSITIONAL {
            return false;
        }
        rules.positional.iter().all(|rule| {
            if rule.tag != tag {
                return true;
            }
            rule.scope.is_some_and(|(sheet, rule, index)| {
                let sel = &self.sheets[sheet].1.rules[rule].selectors.0[index];
                crate::selector::outside_subject_scope(sel, el)
            })
        })
    }

    fn sharing_rules(&self) -> &SharingRules {
        self.sharing.get_or_init(|| {
            let mut rules = SharingRules::default();
            for (s, (_, sheet)) in self.sheets.iter().enumerate() {
                for (r, rule) in sheet.rules.iter().enumerate() {
                    for (i, sel) in rule.selectors.0.iter().enumerate() {
                        if let Some(tag) = note_sharing_hazard(sel, 0, &mut rules.subject)
                            && rules.positional.len() <= MAX_POSITIONAL
                        {
                            let link = sel.complex.parts[0].1;
                            let scope =
                                matches!(link, Some(Combinator::Child | Combinator::Descendant))
                                    .then_some((s, r, i));
                            rules.positional.push(Positional { tag, scope });
                        }
                        note_sharing_hazard(sel, 1, &mut rules.parent);
                    }
                }
            }
            rules
        })
    }

    /// Compute the style of `el`. `parent` is the already-computed parent style
    /// (None for the root). `inline` are declarations from `style="..."`.
    pub fn compute<E: ElementRef>(
        &self,
        el: E,
        parent: Option<&ComputedStyle>,
        inline: &[LonghandDecl],
    ) -> ComputedStyle {
        self.cascade(el, parent, inline, None).0
    }

    /// The style of `el`'s pseudo-element `name` (`before`, `after`,
    /// `marker`; ADR-0180), inheriting from `el`'s own style `owner`.
    /// `None` when no rule selects it.
    pub fn compute_pseudo<E: ElementRef>(
        &self,
        el: E,
        name: &str,
        owner: &ComputedStyle,
    ) -> Option<ComputedStyle> {
        // the filter knows the pseudo-elements boxes are made from
        if !self.uses_pseudo(name)
            || (matches!(name, "before" | "after") && !self.may_have_pseudo(el))
            || !self.pseudo_matches(el, name)
        {
            return None;
        }
        let (style, matched) = self.cascade(el, Some(owner), &[], Some(name));
        matched.then_some(style)
    }

    /// Whether some rule selects `el`'s pseudo-element `name`: checked
    /// before a cascade, which builds a whole style first. Once a sheet has
    /// a `::before` - the UA's `q::before` (ADR-0266) - every element asks.
    fn pseudo_matches<E: ElementRef>(&self, el: E, name: &str) -> bool {
        self.sheets.iter().any(|(_, sheet)| {
            sheet.rule_index().pseudo.iter().any(|&k| {
                let rule = &sheet.rules[k as usize];
                (!rule.starting || self.starting.get())
                    && self.media_matches(rule.media.as_ref())
                    && container_matches(rule.container.as_ref(), el)
                    && best_pseudo_match(rule, el, name).is_some()
            })
        })
    }

    /// [`Self::compute`] for `el` itself (`pseudo: None`) or one of its
    /// pseudo-elements; also whether any rule applied.
    fn cascade<E: ElementRef>(
        &self,
        el: E,
        parent: Option<&ComputedStyle>,
        inline: &[LonghandDecl],
        pseudo: Option<&str>,
    ) -> (ComputedStyle, bool) {
        let mut style = match parent {
            Some(p) => ComputedStyle::inherit_from(p),
            None => ComputedStyle::initial(),
        };

        // gather (priority, decl) - a handful for most elements, so keep it on
        // the stack. A control's are more: a focused `<input>`'s UA rules and
        // a page's give over 32 longhands (`border` alone is 12), and 16
        // spilled on every restyle of one; 64 is 1.5 KiB of a leaf frame
        let mut applicable: SmallVec<[(Priority, &LonghandDecl); 64]> = SmallVec::new();
        let mut candidates: SmallVec<[u32; 32]> = SmallVec::new();
        for (sheet_ix, (origin, sheet)) in self.sheets.iter().enumerate() {
            // a later sheet's rule follows an earlier sheet's (two UA sheets,
            // ADR-0200; `add_author_css` after the page's `<style>`)
            let sheet_order = (sheet_ix as u64) << 32;
            // only the rules filed under this element's keys (ADR-0078), in
            // sheet order - the order the full scan visits them in
            candidates.clear();
            let indexed = match pseudo {
                // the pseudo-element rules, already in sheet order
                Some(_) => {
                    candidates.extend_from_slice(&sheet.rule_index().pseudo);
                    true
                }
                None => sheet.rule_index().candidates(el, &mut candidates),
            };
            if indexed && pseudo.is_none() {
                candidates.sort_unstable();
                candidates.dedup();
            }
            let n = if indexed {
                candidates.len()
            } else {
                sheet.rules.len()
            };
            for k in 0..n {
                let rule = &sheet.rules[if indexed { candidates[k] as usize } else { k }];
                if rule.starting && !self.starting.get() {
                    continue;
                }
                if !self.media_matches(rule.media.as_ref()) {
                    continue;
                }
                if !container_matches(rule.container.as_ref(), el) {
                    continue;
                }
                let spec = match pseudo {
                    Some(name) => best_pseudo_match(rule, el, name),
                    None => best_match(rule, el),
                };
                if let Some(spec) = spec {
                    for d in &rule.decls {
                        applicable.push((
                            Priority::new(
                                *origin,
                                d.important,
                                spec,
                                sheet_order | u64::from(rule.source_order),
                            ),
                            d,
                        ));
                    }
                }
            }
        }
        let matched = !applicable.is_empty();
        for d in inline {
            applicable.push((Priority::new(Origin::Inline, d.important, 0, u64::MAX), d));
        }

        applicable.sort_by_key(|a| a.0);

        let parent_fs = parent.map(|p| p.font_size).unwrap_or(self.root_font_size);

        // this element's `min()` / `max()` expressions (`LengthValue::Expr`)
        crate::calc::begin_exprs();

        // pass 0: this element's own custom properties, before anything that
        // may reference them through `var()` (inherited ones are already in
        // `style.custom`); in priority order, so the last one wins
        for (_, d) in &applicable {
            if matches!(d.setter, Setter::Custom(..)) {
                apply_setter(&mut style, &d.setter, parent_fs, self.root_font_size);
            }
        }

        // pass 1: font-size (so em/letter-spacing resolve against the right
        // size) - the last `font-size`, including one a `var()` declaration
        // of `font-size` / `font` expands to
        // what a deferred declaration's mixed-unit `calc()` resolves against
        // (ADR-0079); a container is looked up only for a `cq*` unit
        let container_for = |v: &str| {
            v.contains("cq")
                .then(|| el.nearest_container(None).and_then(|c| c.size))
                .flatten()
        };
        let mut font_size: Option<LengthValue> = None;
        for (_, d) in &applicable {
            #[cfg(feature = "tree")]
            if !valid_tree_setter(&d.setter, &self.diagnostics) {
                continue;
            }
            match &d.setter {
                // and `direction`, which the logical properties below
                // resolve against (ADR-0202)
                Setter::Direction(v) => style.direction = *v,
                Setter::Global(name, g) if name == "direction" => {
                    style.direction = match parent {
                        Some(p) if g.from_parent(name) => p.direction,
                        _ => crate::properties::Direction::Ltr,
                    };
                }
                Setter::FontSize(lv) => font_size = Some(*lv),
                // `font-size: inherit` / `initial` (ADR-0123): the parent's
                // px, or the initial `medium`
                Setter::Global(name, g) if name == "font-size" => {
                    let px = match parent {
                        Some(p) if g.from_parent(name) => p.font_size,
                        _ => ComputedStyle::initial().font_size,
                    };
                    font_size = Some(LengthValue::Dip(px));
                }
                Setter::Pending(name, v) if name == "font-size" || name == "font" => {
                    // em and % are the parent's here
                    let ctx = self.resolve_ctx(parent_fs, container_for(v));
                    for e in self
                        .expand_pending(name, v, style.custom.as_slice(), ctx)
                        .iter()
                    {
                        if let Setter::FontSize(lv) = e.setter {
                            font_size = Some(lv);
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(lv) = &font_size {
            // Only walk ancestors for a container when a `cq*` unit is
            // actually the value here - the common case (`px`/`em`/`%`)
            // never pays for the lookup.
            let container_size = if matches!(
                lv,
                LengthValue::Cqw(_)
                    | LengthValue::Cqh(_)
                    | LengthValue::Cqi(_)
                    | LengthValue::Cqb(_)
                    | LengthValue::Cqmin(_)
                    | LengthValue::Cqmax(_)
            ) {
                el.nearest_container(None).and_then(|c| c.size)
            } else {
                None
            };
            let rc = self.resolve_ctx(parent_fs, container_size);
            if let Some(px) = self.resolve_font_size(*lv, &rc) {
                style.font_size = px.max(1.0);
            }
        }

        // the initial style, built only if a CSS-wide keyword wants it
        let mut initial: Option<ComputedStyle> = None;
        // pass 2: everything else, ascending priority (last wins); a `var()`
        // declaration expands in place, so it competes with plain ones by
        // priority exactly like a plain declaration would
        let resolved_fs = style.font_size;
        for (_, d) in &applicable {
            #[cfg(feature = "tree")]
            if !valid_tree_setter(&d.setter, &self.diagnostics) {
                continue;
            }
            match &d.setter {
                Setter::FontSize(_) | Setter::Custom(..) => {}
                Setter::Pending(name, v) => {
                    // a percentage is of a box only layout knows
                    let ctx = ResolveCtx {
                        percent_basis: f32::NAN,
                        ..self.resolve_ctx(resolved_fs, container_for(v))
                    };
                    for e in self
                        .expand_pending(name, v, style.custom.as_slice(), ctx)
                        .iter()
                    {
                        #[cfg(feature = "tree")]
                        if !valid_tree_setter(&e.setter, &self.diagnostics) {
                            continue;
                        }
                        match &e.setter {
                            Setter::FontSize(_) => {}
                            // `var()` that came to a CSS-wide keyword (ADR-0123)
                            Setter::Global(n, g) => match parent {
                                Some(p) if g.from_parent(n) => {
                                    crate::global::copy(&mut style, p, n)
                                }
                                _ => {
                                    let initial =
                                        initial.get_or_insert_with(ComputedStyle::initial);
                                    crate::global::copy(&mut style, initial, n)
                                }
                            },
                            s => apply_setter(&mut style, s, resolved_fs, self.root_font_size),
                        }
                    }
                }
                // a CSS-wide keyword (ADR-0123): the longhand from the
                // parent, or from the initial style
                Setter::Global(name, g) => match parent {
                    Some(p) if g.from_parent(name) => crate::global::copy(&mut style, p, name),
                    _ => {
                        let initial = initial.get_or_insert_with(ComputedStyle::initial);
                        crate::global::copy(&mut style, initial, name)
                    }
                },
                s => apply_setter(&mut style, s, resolved_fs, self.root_font_size),
            }
        }

        // inherited custom props already copied by inherit_from; substitute var()
        // in the raw bag now that all customs are known.
        resolve_vars_in_raw(&mut style, &self.diagnostics);

        // `currentcolor` (ADR-0116): `color: currentcolor` is the parent's
        // colour; the colours that follow `color` take it now
        if style.current_color & crate::properties::current_color::TEXT != 0 {
            style.color = parent.map_or(ComputedStyle::initial().color, |p| p.color);
            style.current_color &= !crate::properties::current_color::TEXT;
        }
        style.apply_current_color(0);

        let exprs = crate::calc::take_exprs();
        if !exprs.is_empty() {
            style.calc_exprs = Some(std::rc::Rc::new(exprs));
        }
        (style, matched)
    }

    /// A `Setter::Pending` declaration (ADR-0073): substitute its `var()`s
    /// from `customs` (custom -> custom chains included, bounded so a cycle
    /// can't spin) and parse the result like any declaration. Empty when a
    /// variable is unresolved and has no fallback (diagnosed by
    /// `substitute_vars`) or the substituted value doesn't parse - the
    /// declaration is then ignored, as an invalid-at-computed-value-time one.
    /// A mixed-unit `calc()` resolves against `ctx` (ADR-0079).
    fn expand_pending(
        &self,
        name: &str,
        value: &str,
        customs: &[crate::properties::CustomProp],
        ctx: ResolveCtx,
    ) -> Expanded {
        // one that depends on the palette only is expanded once per thread
        // (ADR-0257); a `var()` depends on the element, and never looks here
        let key = (value.as_ptr() as usize, value.len(), self.palette_id);
        let cacheable = !value.contains("var(");
        if cacheable
            && let Some(hit) = EXPANDED.with(|c| {
                c.borrow()
                    .get(&key)
                    .filter(|e| e.name == name && e.text == value)
                    .map(|e| e.decls.clone())
            })
        {
            return Expanded::Shared(hit);
        }
        let out = self.expand_pending_now(name, value, customs, ctx);
        if cacheable && palette_only(value) {
            let decls: std::rc::Rc<[LonghandDecl]> = out.into();
            EXPANDED.with(|c| {
                let mut c = c.borrow_mut();
                if c.len() >= EXPANDED_MAX {
                    c.clear();
                }
                c.insert(
                    key,
                    ExpandedEntry {
                        name: name.to_string(),
                        text: value.to_string(),
                        decls: decls.clone(),
                    },
                );
            });
            return Expanded::Shared(decls);
        }
        Expanded::Owned(out)
    }

    fn expand_pending_now(
        &self,
        name: &str,
        value: &str,
        customs: &[crate::properties::CustomProp],
        ctx: ResolveCtx,
    ) -> Vec<LonghandDecl> {
        // borrowed until a substitution makes a new value
        let mut v = std::borrow::Cow::Borrowed(value);
        for _ in 0..8 {
            if !v.contains("var(") {
                break;
            }
            v = substitute_vars(&v, customs, name, &self.diagnostics).into();
        }
        let mut out = Vec::new();
        if !v.contains("var(") && !v.trim().is_empty() {
            // with this document's functions, host-registered ones included
            crate::functions::with_active_registry(&self.functions, &self.diagnostics, || {
                if crate::calc::with_context(ctx, || {
                    crate::properties::parse_declaration(name, &v, false, &mut out);
                }) {
                    self.viewport_units.set(true);
                }
            });
        }
        out
    }

    fn resolve_font_size(&self, length: LengthValue, ctx: &ResolveCtx) -> Option<f32> {
        if length.viewport_relative() {
            self.viewport_units.set(true);
        }
        length.resolve(ctx)
    }

    /// Whether a viewport change since `before` can affect the cascade.
    /// Symbolic lengths like width:50vw are resolved again during layout.
    pub fn viewport_affects_style(&self, before: &MediaContext) -> bool {
        self.viewport_units.get()
            || self.has_container_queries()
            || self.has_media
                && self.sheets.iter().any(|(_, sheet)| {
                    sheet
                        .rules
                        .iter()
                        .filter_map(|r| r.media.as_ref())
                        .any(|q| self.media_changed(q, before))
                })
    }

    /// Compare complete query lists, including nested media conditions.
    pub fn media_changed(&self, query: &MediaQuery, before: &MediaContext) -> bool {
        matches_query(query, &self.media) != matches_query(query, before)
    }

    fn resolve_ctx(&self, font_size: f32, container_size: Option<(f32, f32)>) -> ResolveCtx {
        ResolveCtx {
            font_size,
            root_font_size: self.root_font_size,
            viewport_w: self.media.viewport_w,
            viewport_h: self.media.viewport_h,
            percent_basis: font_size, // for font-size %, basis is parent size
            container_size,
        }
    }

    /// Test a stylesheet/import media condition against the current environment.
    pub fn media_matches(&self, mq: Option<&MediaQuery>) -> bool {
        let Some(mq) = mq else { return true };
        matches_query(mq, &self.media)
    }
}

impl Default for Stylist {
    fn default() -> Self {
        Self::new()
    }
}

/// If the selected compound is position-dependent -
/// structural pseudo, or reached by a sibling combinator - record which tag it
/// disqualifies from sibling style sharing (or all tags, if it has no type).
fn note_sharing_hazard(
    sel: &Selector,
    index: usize,
    out: &mut StyleSharing,
) -> Option<byteyarn::Yarn> {
    let (key, link) = sel.complex.parts.get(index)?;
    let sibling_linked = matches!(
        link,
        Some(Combinator::NextSibling | Combinator::LaterSibling)
    );
    if !sibling_linked && !compound_is_structural(key) {
        return None;
    }
    match key.simples.iter().find_map(|s| match s {
        SimpleSelector::Type(t) => Some(t.to_ascii_lowercase()),
        _ => None,
    }) {
        Some(tag) => {
            let name = (index == 0).then(|| byteyarn::Yarn::copy(&tag));
            out.blocked_tags.insert(tag);
            name
        }
        None => {
            out.block_all = true;
            None
        }
    }
}

fn compound_is_structural(c: &CompoundSelector) -> bool {
    c.simples.iter().any(|s| match s {
        SimpleSelector::Pseudo(p) => pseudo_is_structural(p),
        _ => false,
    })
}

fn pseudo_is_structural(p: &PseudoClass) -> bool {
    use PseudoClass::*;
    match p {
        FirstChild | LastChild | OnlyChild | FirstOfType | LastOfType | OnlyOfType | Empty
        | NthChild(_) | NthLastChild(_) | NthOfType(_) | NthLastOfType(_) => true,
        // `:root` matches only <html> (no siblings) - safe.
        State(_) | Enabled | Disabled | ReadWrite | ReadOnly | Root => false,
        // the element's own `dir` or its ancestors': a sibling sharing a
        // style has the same ancestors
        Dir(_) => false,
        Not(list) | Is(list) | Where(list) => list.iter().any(compound_is_structural),
    }
}

/// [`best_match`] for `el`'s pseudo-element `name` (ADR-0180).
fn best_pseudo_match<E: ElementRef>(rule: &StyleRule, el: E, name: &str) -> Option<u32> {
    rule.selectors
        .0
        .iter()
        .filter(|sel| crate::selector::matches_pseudo(sel, el, name))
        .map(|sel| sel.specificity.as_u32())
        .max()
}

fn best_match<E: ElementRef>(rule: &StyleRule, el: E) -> Option<u32> {
    let mut best = None;
    for sel in &rule.selectors.0 {
        if sel.has_pseudo_element.is_some() {
            continue; // pseudo-element rules handled by the box tree, not here
        }
        if selector_matches(sel, el) {
            let s = sel.specificity.as_u32();
            best = Some(best.map_or(s, |b: u32| b.max(s)));
        }
    }
    best
}

// ---------------------------------------------------------------------------
// priority
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Priority {
    layer: u8,
    specificity: u32,
    /// the sheet's place among the stylist's, then the rule's in its sheet
    order: u64,
}

impl Priority {
    fn new(origin: Origin, important: bool, specificity: u32, order: u64) -> Self {
        // ascending = higher priority
        let layer = match (origin, important) {
            (Origin::UserAgent, false) => 0,
            (Origin::User, false) => 1,
            (Origin::Author, false) => 2,
            (Origin::Inline, false) => 3,
            (Origin::Author, true) => 4,
            (Origin::User, true) => 5,
            (Origin::UserAgent, true) => 6,
            (Origin::Inline, true) => 7,
        };
        Priority {
            layer,
            specificity,
            order,
        }
    }
}

// ---------------------------------------------------------------------------
// applying a setter
// ---------------------------------------------------------------------------

/// Set a [`RareStyle`](crate::RareStyle) field - only if it changes, so a
/// rule restating the initial value doesn't allocate the block (ADR-0092).
macro_rules! set_rare {
    ($s:expr, $field:ident, $v:expr) => {{
        let v = $v;
        if $s.rare().$field != v {
            $s.rare_mut().$field = v;
        }
    }};
}

/// Set a [`RareInherited`](crate::RareInherited) field - only if it
/// changes, so restating the inherited value keeps sharing the parent's
/// block (ADR-0092).
macro_rules! set_inh {
    ($s:expr, $field:ident, $v:expr) => {{
        let v = $v;
        if $s.inh().$field != v {
            $s.inh_mut().$field = v;
        }
    }};
}

/// The `transition-*` lists to set one of - created at their initial
/// values on first use (ADR-0093).
fn transition_mut(s: &mut ComputedStyle) -> &mut crate::transition::TransitionStyle {
    s.rare_mut().transition.get_or_insert_with(Default::default)
}

/// The `animation-*` lists to set one of - created at their initial
/// values on first use (ADR-0097).
fn animation_mut(s: &mut ComputedStyle) -> &mut crate::animation::AnimationStyle {
    s.rare_mut().animation.get_or_insert_with(Default::default)
}

fn apply_setter(s: &mut ComputedStyle, setter: &Setter, font_size: f32, root_fs: f32) {
    use Setter::*;
    match setter {
        // `direction` itself is set before everything else (pass 1), so a
        // logical side resolves against the element's final direction
        Inline(edge, inner) => apply_setter(
            s,
            &inner.on_side(edge.side(s.direction)),
            font_size,
            root_fs,
        ),
        Direction(v) => s.direction = *v,
        UnicodeBidi(v) => set_rare!(s, unicode_bidi, *v),
        Display(v) => s.display = *v,
        Position(v) => s.position = *v,
        BoxSizing(v) => s.box_sizing = *v,
        Inset(side, l) => set_side(&mut s.inset, *side, *l),
        Width(l) => s.width = *l,
        Height(l) => s.height = *l,
        MinWidth(l) => s.min_width = *l,
        MinHeight(l) => s.min_height = *l,
        MaxWidth(l) => s.max_width = *l,
        MaxHeight(l) => s.max_height = *l,
        Margin(side, l) => set_side(&mut s.margin, *side, *l),
        Padding(side, l) => set_side(&mut s.padding, *side, *l),
        BorderWidth(side, w) => set_side_w(&mut s.border_width, *side, *w),
        BorderStyleSide(side, v) => set_side_style(&mut s.border_style, *side, *v),
        BorderColorSide(side, c) => {
            set_side_color(&mut s.border_color, *side, *c);
            s.current_color &= !crate::properties::current_color::border(*side);
        }
        CurrentColor(bits) => s.current_color |= *bits,
        // resolved by `Stylist::compute`, where the parent is known (ADR-0123)
        Global(..) => {}
        BorderRadius(r) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            for (i, l) in r.iter().enumerate() {
                set_corner_radius(s, i, *l, &rc);
            }
        }
        BorderCornerRadius(i, l) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            set_corner_radius(s, *i, *l, &rc);
        }
        OutlineWidth(v) => set_rare!(s, outline_width, *v),
        OutlineStyle(v) => set_rare!(s, outline_style, *v),
        OutlineColor(c) => {
            set_rare!(s, outline_color, *c);
            s.current_color &= !crate::properties::current_color::OUTLINE;
        }
        OutlineOffset(v) => set_rare!(s, outline_offset, *v),
        OverflowX(v) => s.overflow_x = *v,
        OverflowY(v) => s.overflow_y = *v,
        ZIndex(v) => set_rare!(s, z_index, *v),
        ContainerType(v) => set_rare!(s, container_type, *v),
        ContainerName(v) => set_rare!(s, container_name, v.as_deref().map(byteyarn::Yarn::copy)),
        AppRegion(v) => set_rare!(s, app_region, *v),
        FlexDirection(v) => s.flex_direction = *v,
        FlexWrap(v) => s.flex_wrap = *v,
        FlexGrow(v) => s.flex_grow = *v,
        FlexShrink(v) => s.flex_shrink = *v,
        FlexBasis(l) => s.flex_basis = *l,
        JustifyContent(v) => s.justify_content = *v,
        AlignItems(v) => s.align_items = *v,
        AlignSelf(v) => s.align_self = *v,
        AlignContent(v) => s.align_content = *v,
        RowGap(l) => s.row_gap = *l,
        ColumnGap(l) => s.column_gap = *l,
        Order(v) => s.order = *v,
        #[cfg(feature = "grid")]
        GridTemplateColumns(v) => s.grid_mut().template_columns = v.clone(),
        #[cfg(feature = "grid")]
        GridTemplateRows(v) => s.grid_mut().template_rows = v.clone(),
        #[cfg(feature = "grid")]
        GridAutoFlow(v) => s.grid_mut().auto_flow = *v,
        #[cfg(feature = "grid")]
        GridColumn(v) => s.grid_mut().column = *v,
        #[cfg(feature = "grid")]
        GridRow(v) => s.grid_mut().row = *v,
        Color(c) => {
            s.color = *c;
            s.current_color &= !crate::properties::current_color::TEXT;
        }
        FontFamily(f) => s.font_family = byteyarn::Yarn::copy(f),
        FontSize(_) => {} // handled in pass 1
        FontWeight(w) => s.font_weight = *w,
        FontStyleP(v) => s.font_style = *v,
        LineHeightP(v) => s.line_height = *v,
        TextAlign(v) => s.text_align = *v,
        WhiteSpace(v) => s.white_space = *v,
        LetterSpacing(l) => {
            let v = l.resolve_or_zero(&resolve_ctx_px(font_size, root_fs));
            set_inh!(s, letter_spacing, v);
        }
        VerticalAlign(v) => set_rare!(s, vertical_align, *v),
        TextOverflow(v) => set_rare!(s, text_overflow, *v),
        TextIndent(l) => {
            let v = l.resolve_or_zero(&resolve_ctx_px(font_size, root_fs));
            set_inh!(s, text_indent, v);
        }
        ScrollbarWidth(l) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            set_inh!(s, scrollbar_width, l.resolve_or_zero(&rc).max(0.0));
        }
        ScrollbarColor(thumb, track) => set_inh!(s, scrollbar_color, (*thumb, *track)),
        ScrollbarReveal(r) => set_inh!(s, scrollbar_reveal, *r),
        InterpolateSize(k) => set_inh!(s, interpolate_size, *k),
        TextTransform(t) => set_inh!(s, text_transform, *t),
        OverflowWrap(v) => set_inh!(s, overflow_wrap, *v),
        TabKey(k) => set_inh!(s, tab_key, *k),
        ListItem(b) => s.list_item = *b,
        ListStyleType(t) => set_inh!(s, list_style_type, *t),
        ListStylePosition(p) => set_inh!(s, list_style_position, *p),
        Interactivity(i) => set_inh!(s, interactivity, *i),
        TabSpaces(n) => set_inh!(s, tab_size, crate::properties::TabSize::Spaces(*n)),
        TabLength(l) => {
            let v = l.resolve_or_zero(&resolve_ctx_px(font_size, root_fs));
            set_inh!(s, tab_size, crate::properties::TabSize::Px(v.max(0.0)));
        }
        WordBreak(v) => set_inh!(s, word_break, *v),
        CaretColor(c) => set_inh!(s, caret_color, *c),
        CaretShape(k) => set_inh!(s, caret_shape, *k),
        CaretAnimation(k) => set_inh!(s, caret_animation, *k),
        CaretBlinkTime(t) => set_inh!(s, caret_blink_time, *t),
        CaretForeground(c) => set_inh!(s, caret_foreground, *c),
        ScrollbarMarginEnds(l) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            let mut m = s.rare().scrollbar_margin;
            m.ends = l.as_ref().map(|v| v.resolve_or_zero(&rc).max(0.0));
            set_rare!(s, scrollbar_margin, m);
        }
        ScrollbarMarginInner(l) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            let mut m = s.rare().scrollbar_margin;
            m.inner = l.resolve_or_zero(&rc).max(0.0);
            set_rare!(s, scrollbar_margin, m);
        }
        ScrollbarMarginOuter(l) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            let mut m = s.rare().scrollbar_margin;
            m.outer = l.resolve_or_zero(&rc).max(0.0);
            set_rare!(s, scrollbar_margin, m);
        }
        ScrollbarGutter(g) => set_rare!(s, scrollbar_gutter, *g),
        ScrollbarDrag(mode) => set_rare!(s, scrollbar_drag, *mode),
        ScrollbarThumbMargin(block, inline) => {
            let rc = resolve_ctx_px(font_size, root_fs);
            let v = (
                block.resolve_or_zero(&rc).max(0.0),
                inline.resolve_or_zero(&rc).max(0.0),
            );
            set_rare!(s, scrollbar_thumb_margin, v);
        }
        BackgroundColor(c) => {
            s.background_color = *c;
            s.current_color &= !crate::properties::current_color::BACKGROUND;
        }
        Opacity(v) => s.opacity = *v,
        Visibility(v) => s.visibility = *v,
        PointerEvents(v) => s.pointer_events = *v,
        Cursor(v) => set_inh!(s, cursor, v.as_deref().map(byteyarn::Yarn::copy)),
        TransitionProperty(v) => transition_mut(s).property = v.clone(),
        TransitionDuration(v) => transition_mut(s).duration = v.clone(),
        TransitionDelay(v) => transition_mut(s).delay = v.clone(),
        TransitionTimingFunction(v) => transition_mut(s).timing = v.clone(),
        TransitionBehavior(v) => transition_mut(s).allow_discrete = v.clone(),
        AnimationName(v) => animation_mut(s).name = v.clone(),
        AnimationDuration(v) => animation_mut(s).duration = v.clone(),
        AnimationTimingFunction(v) => animation_mut(s).timing = v.clone(),
        AnimationDelay(v) => animation_mut(s).delay = v.clone(),
        AnimationIterationCount(v) => animation_mut(s).iteration_count = v.clone(),
        AnimationDirection(v) => animation_mut(s).direction = v.clone(),
        AnimationFillMode(v) => animation_mut(s).fill_mode = v.clone(),
        AnimationPlayState(v) => animation_mut(s).paused = v.clone(),
        ScrollBehaviorSmooth(v) => set_rare!(s, scroll_smooth, *v),
        Behavior(names) => {
            if s.rare().behavior != *names {
                s.rare_mut().behavior = names.clone();
            }
        }
        Material(names) => {
            if s.rare().material != *names {
                s.rare_mut().material = names.clone();
            }
        }
        Raw(k, v) => {
            let raw = &mut s.rare_mut().raw;
            if let Some(slot) = raw.iter_mut().find(|(kk, _)| kk == k) {
                slot.1 = v.clone();
            } else {
                raw.push((k.clone(), v.clone()));
            }
        }
        Custom(k, v) => s.custom.set(k, v),
        // expanded by the cascade itself (`Stylist::expand_pending`)
        Pending(..) => {}
    }
}

/// A `ResolveCtx` for lengths that only need font/root-font relative units
/// (no viewport, `%` basis = font size). Used by non-layout scalar properties.
fn resolve_ctx_px(font_size: f32, root_fs: f32) -> ResolveCtx {
    ResolveCtx {
        font_size,
        root_font_size: root_fs,
        viewport_w: 0.0,
        viewport_h: 0.0,
        percent_basis: font_size,
        // These scalar properties (letter-spacing, text-indent, scrollbar
        // metrics) run from `apply_setter`, a free function with no element
        // handle to walk ancestors from -- a `cq*` unit here computes to
        // zero rather than being container-aware (ADR-0054 v1 gap; real-
        // world container-query usage is width/height/font-size/padding).
        container_size: None,
    }
}

fn set_side(sl: &mut crate::properties::SideLengths, side: Side, l: LengthValue) {
    match side {
        Side::Top => sl.top = l,
        Side::Right => sl.right = l,
        Side::Bottom => sl.bottom = l,
        Side::Left => sl.left = l,
    }
}
fn set_side_w(sl: &mut crate::properties::SideWidths, side: Side, w: f32) {
    match side {
        Side::Top => sl.top = w,
        Side::Right => sl.right = w,
        Side::Bottom => sl.bottom = w,
        Side::Left => sl.left = w,
    }
}
fn set_side_style(
    sl: &mut crate::properties::SideStyles,
    side: Side,
    v: crate::properties::BorderStyle,
) {
    match side {
        Side::Top => sl.top = v,
        Side::Right => sl.right = v,
        Side::Bottom => sl.bottom = v,
        Side::Left => sl.left = v,
    }
}
fn set_side_color(sl: &mut crate::properties::SideColors, side: Side, v: rwg_value::Color) {
    match side {
        Side::Top => sl.top = v,
        Side::Right => sl.right = v,
        Side::Bottom => sl.bottom = v,
        Side::Left => sl.left = v,
    }
}

// ---------------------------------------------------------------------------
// var() in the raw bag
// ---------------------------------------------------------------------------

thread_local! {
    /// Deferred declarations that depend on the palette only, expanded
    /// (ADR-0257): a system colour in a control's rule is parsed once per
    /// thread, not per element per restyle nor per document. Keyed by the
    /// address of the declaration's text and the palette's number; the
    /// property and the text are kept and compared, as an address may come
    /// again for another declaration once its sheet is gone.
    static EXPANDED: std::cell::RefCell<
        std::collections::HashMap<(usize, usize, u32), ExpandedEntry>,
    > = std::cell::RefCell::new(std::collections::HashMap::new());
    /// the palettes seen, their numbers their indexes
    static PALETTES: std::cell::RefCell<Vec<crate::system_colors::SystemColors>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// [`EXPANDED`] holds at most this many: a thread loading page after page
/// starts over then, not growing for ever.
const EXPANDED_MAX: usize = 4096;

struct ExpandedEntry {
    name: String,
    text: String,
    decls: std::rc::Rc<[LonghandDecl]>,
}

/// `colors`' number: the same for equal palettes.
fn palette_id(colors: &crate::system_colors::SystemColors) -> u32 {
    PALETTES.with(|p| {
        let mut p = p.borrow_mut();
        match p.iter().position(|c| c == colors) {
            Some(i) => i as u32,
            None => {
                p.push(colors.clone());
                (p.len() - 1) as u32
            }
        }
    })
}

/// A deferred declaration, expanded: this element's own, or shared from the
/// stylist's cache.
enum Expanded {
    Owned(Vec<LonghandDecl>),
    Shared(std::rc::Rc<[LonghandDecl]>),
}

impl std::ops::Deref for Expanded {
    type Target = [LonghandDecl];
    fn deref(&self) -> &[LonghandDecl] {
        match self {
            Expanded::Owned(v) => v,
            Expanded::Shared(s) => s,
        }
    }
}

/// `value` (no `var()` in it) gives the same declarations for every
/// element while the palette stays: only built-in functions and
/// `sys-color()` (a host's may change its answer), and no length relative
/// to the element (`em`, `%`, viewport units, ...).
fn palette_only(value: &str) -> bool {
    crate::tokenizer::tokenize(value).iter().all(|t| match t {
        crate::tokenizer::Token::Function(f) => {
            f.eq_ignore_ascii_case(crate::system_colors::FUNCTION)
                || crate::functions::is_standard(f)
        }
        crate::tokenizer::Token::Percentage(_) => false,
        crate::tokenizer::Token::Dimension { unit, .. } => {
            ["px", "deg", "rad", "turn", ident::S, ident::MS]
                .iter()
                .any(|u| unit.eq_ignore_ascii_case(u))
        }
        _ => true,
    })
}

fn resolve_vars_in_raw(s: &mut ComputedStyle, diagnostics: &rwg_diagnostics::Diagnostics) {
    let customs = s.custom.clone();
    let customs = customs.as_slice();
    // most styles have no raw property, let alone a `var()` in one: don't
    // allocate their rare block
    if !s.raw().iter().any(|(_, v)| v.contains("var(")) {
        return;
    }
    let raw = &mut s.rare_mut().raw;
    let mut changed = true;
    let mut guard = 0;
    while changed && guard < 8 {
        changed = false;
        guard += 1;
        for (prop, value) in raw.iter_mut() {
            if value.contains("var(") {
                let new = substitute_vars(value, customs, prop, diagnostics);
                if new != *value {
                    *value = new;
                    changed = true;
                }
            }
        }
    }
}

#[cfg(feature = "tree")]
fn valid_tree_setter(setter: &Setter, diagnostics: &rwg_diagnostics::Diagnostics) -> bool {
    let Setter::Raw(name, value) = setter else {
        return true;
    };
    let valid = match name.as_str() {
        ident::TREE_SELECTION_AREA | ident::TREE_HIT_AREA => {
            matches!(value.as_str(), ident::LABEL | ident::CONTENT | ident::ROW)
        }
        ident::TREE_EXPAND_TRIGGER => matches!(
            value.as_str(),
            ident::EXPANDER | ident::CONTENT_CLICK | ident::CONTENT_DOUBLE_CLICK
        ),
        ident::TREE_LINES => matches!(
            value.as_str(),
            ident::NONE | ident::BRANCHES | ident::GUIDES
        ),
        _ => true,
    };
    if !valid {
        diagnostics.emit(rwg_diagnostics::Diagnostic::new(
            rwg_diagnostics::DiagnosticLevel::Warn,
            "css.tree",
            format!("invalid {name}: {value}"),
        ));
    }
    valid
}

fn substitute_vars(
    input: &str,
    customs: &[crate::properties::CustomProp],
    prop: &str,
    diagnostics: &rwg_diagnostics::Diagnostics,
) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(at) = rest.find("var(") {
        out.push_str(&rest[..at]);
        // find matching ')'
        let bytes = rest.as_bytes();
        let mut depth = 0;
        let start = at + 4;
        let mut j = at;
        while j < bytes.len() {
            match bytes[j] {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        let inner = &rest[start..j];
        let (name, fallback) = match inner.split_once(',') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (inner.trim(), None),
        };
        // the value (or fallback) goes straight into `out`, uncopied
        let val = customs
            .iter()
            .find(|(k, _)| &**k == name)
            .map(|(_, v)| &**v)
            .or(fallback);
        match val {
            Some(v) => out.push_str(v),
            None => diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Warn,
                "css.cascade",
                format!("{prop}: unresolved var({name}), no custom property and no fallback -- treating it as empty"),
            )),
        }
        // an unclosed `var(` runs to the end
        rest = rest.get(j + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// tiny @container evaluator (ADR-0054)
// ---------------------------------------------------------------------------

/// Does `el` sit inside an eligible container matching `cq`? `None` (no
/// `@container` on this rule) always matches, same shape as `media_matches`.
fn container_matches<E: ElementRef>(cq: Option<&ContainerQuery>, el: E) -> bool {
    let Some(cq) = cq else { return true };
    match el.nearest_container(cq.name.as_deref()) {
        // Not yet laid out this pass (`size: None`) is treated the same as
        // "no eligible container" -- the condition doesn't match rather
        // than guessing. A subsequent pass (once the container has a real
        // size cached) will re-evaluate; see the engine's convergence loop.
        Some(info) => info
            .size
            .is_some_and(|(w, h)| eval_container(&cq.condition, w, h)),
        None => false,
    }
}

/// One corner of `border-radius` (ADR-0115): a length in px (`em`, `rem`,
/// `vw` ... resolved here), a percentage kept for the box, or a `calc()`
/// mixing both. A negative radius is 0.
fn set_corner_radius(s: &mut ComputedStyle, i: usize, l: LengthValue, rc: &ResolveCtx) {
    let (px, pct) = match l {
        LengthValue::Percent(p) => (0.0, p),
        LengthValue::Calc { .. } => l.calc_parts().unwrap_or((0.0, 0.0)),
        other => (other.resolve_or_zero(rc), 0.0),
    };
    // a `calc()`'s px part may be negative (`50% - 4px`): the corner's
    // total is clamped when resolved
    let (px, pct) = if pct > 0.0 {
        (px, pct)
    } else {
        (px.max(0.0), 0.0)
    };
    let r = &mut s.border_radius;
    match i {
        0 => r.tl = px,
        1 => r.tr = px,
        2 => r.br = px,
        _ => r.bl = px,
    }
    let i = i.min(3);
    // the rare block only when there's a percentage to keep (ADR-0092)
    if s.rare().border_radius_pct[i] != pct {
        s.rare_mut().border_radius_pct[i] = pct;
    }
    // paint's shortcut past the rare block (ADR-0115)
    s.radius_pct = s.rare().border_radius_pct != [0.0; 4];
}

/// `@container` condition against the container's box (ADR-0114).
fn eval_container(condition: &str, w: f32, h: f32) -> bool {
    crate::query::eval_list(condition, &crate::query::QueryEnv { w, h, media: None })
}

/// `@media` condition against the host's environment (ADR-0114).
fn matches_query(query: &MediaQuery, cx: &MediaContext) -> bool {
    // Each nesting level is evaluated independently and ANDed here.
    query.clauses.iter().all(|clause| eval_media(clause, cx))
}

fn eval_media(query: &str, cx: &MediaContext) -> bool {
    crate::query::eval_list(
        query,
        &crate::query::QueryEnv {
            w: cx.viewport_w,
            h: cx.viewport_h,
            media: Some(cx),
        },
    )
}

// convenience re-exports for consumers of a computed style
impl ComputedStyle {
    /// `line-height` in px given the element's font size.
    pub fn line_height_px(&self) -> f32 {
        match self.line_height {
            LineHeight::Normal => self.font_size * 1.2,
            LineHeight::Number(n) => self.font_size * n,
            LineHeight::Length(lv) => match lv {
                LengthValue::Dip(v) => v,
                LengthValue::Em(v) => v * self.font_size,
                _ => self.font_size * 1.2,
            },
        }
    }

    pub fn is_flex_container(&self) -> bool {
        matches!(
            self.display,
            crate::properties::Display::Flex | crate::properties::Display::InlineFlex
        )
    }

    pub fn align_items_or(&self, dflt: AlignKind) -> AlignKind {
        if matches!(self.align_items, AlignKind::Auto) {
            dflt
        } else {
            self.align_items
        }
    }
}

/// Potential owners of pseudo-elements or dynamic states, by the key the rule index
/// files a subject under (id, else first class, else tag, else `any`).
#[derive(Default)]
struct PseudoOwners {
    ids: rustc_hash::FxHashSet<Box<str>>,
    classes: rustc_hash::FxHashSet<Box<str>>,
    tags: rustc_hash::FxHashSet<Box<str>>,
    any: bool,
}

impl PseudoOwners {
    fn may_match(&self, el: impl ElementRef) -> bool {
        if self.any {
            return true;
        }
        if self.is_empty() {
            return false;
        }
        // rules on tags only - the UA's `q::before`: the element's name
        // against each, with no hashing of its classes
        if self.ids.is_empty() && self.classes.is_empty() && self.tags.len() <= 4 {
            return self.tags.iter().any(|t| el.has_local_name(t));
        }
        let mut hit = false;
        let listed = el.index_keys(&mut |k| {
            hit = hit
                || match k {
                    IndexKey::Id(v) => self.ids.contains(v),
                    IndexKey::Class(v) => self.classes.contains(v),
                    // tag names match ASCII-case-insensitively
                    IndexKey::Tag(v) if v.bytes().any(|b| b.is_ascii_uppercase()) => {
                        self.tags.contains(v.to_ascii_lowercase().as_str())
                    }
                    IndexKey::Tag(v) => self.tags.contains(v),
                };
        });
        hit || !listed
    }

    fn add(&mut self, subject: Option<&[SimpleSelector]>) {
        let simples = subject.unwrap_or(&[]);
        let key = |f: fn(&SimpleSelector) -> Option<&str>| simples.iter().find_map(f);
        if let Some(v) = key(|s| match s {
            SimpleSelector::Id(v) => Some(v.as_str()),
            _ => None,
        }) {
            self.ids.insert(v.into());
        } else if let Some(v) = key(|s| match s {
            SimpleSelector::Class(v) => Some(v.as_str()),
            _ => None,
        }) {
            self.classes.insert(v.into());
        } else if let Some(v) = key(|s| match s {
            SimpleSelector::Type(v) => Some(v.as_str()),
            _ => None,
        }) {
            self.tags.insert(v.to_ascii_lowercase().into());
        } else {
            self.any = true;
        }
    }

    fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.classes.is_empty() && self.tags.is_empty()
    }
}

#[cfg(test)]
mod tests;
