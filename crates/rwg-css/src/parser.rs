//! Stylesheet + inline-style parser.
//!
//! Implements a trimmed version of the CSS Syntax L3 "consume a list of rules" /
//! "consume a declaration" algorithms: enough for qualified rules, `@media`
//! (nested), and graceful skipping of other at-rules.

use crate::properties::{LonghandDecl, parse_declaration};
use crate::selector::{SelectorList, parse_selector_list, resolve_nesting};
use crate::tokenizer::{Token, Tokenizer};
use rwg_value::names::ident;

/// A `@media` prelude, kept as parsed features. v1 evaluates a small subset
/// (`screen`, `all`, `(min-width:)`, `(max-width:)`, `(prefers-color-scheme:)`).
///
/// `clauses` holds one raw prelude string **per nesting level**, outermost
/// first, rather than one combined string. CSS Conditional Rules make a
/// nested `@media` conjunctive with its ancestors, but that "and" has to
/// stay a Rust-level `all()` over each level's own, independently evaluated
/// query - concatenating them into one string (`"(a) and (b)"`) and handing
/// that to the single-string evaluator breaks as soon as an inner clause has
/// its own `not` or comma-OR: `eval_media`'s comma-split and `not`-prefix
/// only apply at the very start of the whole string, so `(not screen)`
/// nested inside a combined string is invisible to them and falls through
/// to "bare feature, assume true" instead of being negated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaQuery {
    pub clauses: Vec<String>,
}

impl MediaQuery {
    pub fn new(raw: String) -> Self {
        MediaQuery { clauses: vec![raw] }
    }

    /// A nested `@media` under `outer` - conjunctive, each level kept as its
    /// own clause (see the struct doc for why not a combined string).
    pub fn nested(outer: &MediaQuery, raw: String) -> Self {
        let mut clauses = outer.clauses.clone();
        clauses.push(raw);
        MediaQuery { clauses }
    }
}

/// An `@container` prelude (ADR-0054): `<name>? <condition>`, kept as a raw
/// condition string (mirroring [`MediaQuery`]'s per-clause strings) rather
/// than a structured AST - evaluated by `cascade`'s small feature set at
/// match time. Unlike `@media`, nested `@container` blocks don't chain
/// (a v1 gap, see `parser.rs`'s `parse_block_contents`): the innermost one
/// simply replaces any outer container query for its own declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerQuery {
    /// `None` matches the nearest container regardless of its `container-name`.
    pub name: Option<String>,
    pub condition: String,
}

fn parse_container_prelude(prelude: &str) -> ContainerQuery {
    let toks = crate::tokenizer::tokenize(prelude);
    let mut i = 0;
    while matches!(toks.get(i), Some(Token::Whitespace)) {
        i += 1;
    }
    // A leading ident that isn't itself a condition keyword is the
    // container-name; `not`/`and`/`or` can't be names (same restriction as
    // media-feature keywords), so their presence here means "no name".
    let name = match toks.get(i) {
        Some(Token::Ident(n)) if !matches!(n.as_ref(), "not" | "and" | "or") => {
            let n = n.to_string();
            i += 1;
            Some(n)
        }
        _ => None,
    };
    let condition = tokens_to_string(&toks[i..]).trim().to_string();
    ContainerQuery { name, condition }
}

#[derive(Clone, Debug)]
pub struct StyleRule {
    pub selectors: SelectorList,
    pub decls: Vec<LonghandDecl>,
    /// document order; lower = earlier
    pub source_order: u32,
    pub media: Option<MediaQuery>,
    pub container: Option<ContainerQuery>,
    /// inside `@starting-style`: applies only to an element's starting
    /// style, the before-change style of an element that appears
    /// (ADR-0108)
    pub starting: bool,
}

/// A standard CSS `@import` request. Resolving its URL is deliberately owned
/// by the engine's existing resource layer, not by the platform-independent
/// parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportRule {
    pub url: String,
    /// The trailing media query, if any, serialized for `MediaContext`.
    pub media: Option<MediaQuery>,
}

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<StyleRule>,
    pub imports: Vec<ImportRule>,
    /// `@font-face`, `@keyframes ...`, `@supports ...` bodies kept verbatim for
    /// later modules. Tuple: (at-keyword, prelude, block-body).
    pub at_rules: Vec<(String, String, String)>,
    /// built from `rules` on the first cascade and kept: a sheet is final
    /// once a stylist holds it (ADR-0078)
    rule_index: std::cell::OnceCell<crate::rule_index::RuleIndex>,
}

impl Stylesheet {
    pub(crate) fn rule_index(&self) -> &crate::rule_index::RuleIndex {
        self.rule_index
            .get_or_init(|| crate::rule_index::RuleIndex::build(&self.rules))
    }

    /// Parse with no diagnostics routing (a malformed selector is still
    /// dropped, just silently) -- most callers, including the hundreds of
    /// existing tests, don't care. Use [`Self::parse_with_diagnostics`] when
    /// the source is real, host-visible author CSS.
    pub fn parse(src: &str) -> Stylesheet {
        Self::parse_with_diagnostics(src, &rwg_diagnostics::Diagnostics::default())
    }

    /// Same grammar as [`Self::parse`], but a dropped rule (currently: an
    /// unparseable selector) is reported through `diagnostics` instead of
    /// vanishing without a trace.
    pub fn parse_with_diagnostics(
        src: &str,
        diagnostics: &rwg_diagnostics::Diagnostics,
    ) -> Stylesheet {
        let toks = tokenize_all(src);
        Self::parse_tokens(&toks, diagnostics)
    }

    /// Parse a sheet whose `url()` references are resolved by its host.
    /// Token-level resolution also covers custom properties and keyframes,
    /// without interpreting strings or comments as resource URLs. Import
    /// strings remain in `imports` for the host to resolve separately.
    pub fn parse_with_url_resolver(
        src: &str,
        diagnostics: &rwg_diagnostics::Diagnostics,
        mut resolve: impl FnMut(&str) -> Option<String>,
    ) -> Stylesheet {
        let mut toks = tokenize_all(src);
        let mut quoted_url = false;
        for token in &mut toks {
            match token {
                Token::Url(url) => {
                    if let Some(absolute) = resolve(url) {
                        *url = absolute.into();
                    }
                }
                Token::Function(name) if name.eq_ignore_ascii_case(ident::URL) => {
                    quoted_url = true;
                    continue;
                }
                Token::Whitespace if quoted_url => continue,
                Token::QuotedString(url) if quoted_url => {
                    if let Some(absolute) = resolve(url) {
                        *url = absolute.into();
                    }
                }
                _ => {}
            }
            quoted_url = false;
        }
        Self::parse_tokens(&toks, diagnostics)
    }

    fn parse_tokens(toks: &[Token<'_>], diagnostics: &rwg_diagnostics::Diagnostics) -> Stylesheet {
        let mut p = RuleParser {
            toks,
            i: 0,
            order: 0,
            diagnostics: diagnostics.clone(),
        };
        let mut sheet = Stylesheet::default();
        p.parse_rule_list(&mut sheet, None, None, /*top_level=*/ true);
        sheet
    }
}

/// Parse the body of a `style="..."` attribute.
pub fn parse_inline_style(src: &str) -> Vec<LonghandDecl> {
    let toks = tokenize_all(src);
    let mut out = Vec::new();
    parse_declaration_block_tokens(&toks, &mut out);
    out
}

fn tokenize_all(src: &str) -> Vec<Token<'_>> {
    let mut t = Tokenizer::new(src);
    let mut v = Vec::new();
    loop {
        match t.next_token() {
            Token::Eof => break,
            tok => v.push(tok),
        }
    }
    v
}

struct RuleParser<'a, 'i> {
    toks: &'a [Token<'i>],
    i: usize,
    order: u32,
    diagnostics: rwg_diagnostics::Diagnostics,
}

impl<'a, 'i> RuleParser<'a, 'i> {
    fn peek(&self) -> Option<&Token<'i>> {
        self.toks.get(self.i)
    }

    fn skip_ws_cdo(&mut self) {
        while matches!(self.peek(), Some(Token::Whitespace) | Some(Token::CdoOrCdc)) {
            self.i += 1;
        }
    }

    fn parse_rule_list(
        &mut self,
        sheet: &mut Stylesheet,
        media: Option<&MediaQuery>,
        container: Option<&ContainerQuery>,
        top_level: bool,
    ) {
        loop {
            self.skip_ws_cdo();
            match self.peek() {
                None => break,
                Some(Token::RBrace) if !top_level => {
                    self.i += 1;
                    break;
                }
                Some(Token::AtKeyword(name)) => {
                    let name = name.to_string();
                    self.i += 1;
                    self.parse_at_rule(sheet, &name, media, container, top_level);
                }
                _ => {
                    self.parse_qualified_rule(sheet, media, container, None);
                }
            }
        }
    }

    fn parse_at_rule(
        &mut self,
        sheet: &mut Stylesheet,
        name: &str,
        outer_media: Option<&MediaQuery>,
        outer_container: Option<&ContainerQuery>,
        top_level: bool,
    ) {
        // collect prelude until `{` or `;`
        let prelude_start = self.i;
        let mut prelude = String::new();
        loop {
            match self.peek() {
                None => return,
                Some(Token::Semicolon) => {
                    self.i += 1;
                    if name.eq_ignore_ascii_case("import")
                        && top_level
                        && sheet.rules.is_empty()
                        && sheet.at_rules.is_empty()
                        && let Some(import) =
                            parse_import_prelude(&self.toks[prelude_start..self.i - 1])
                    {
                        sheet.imports.push(import);
                    }
                    return;
                }
                Some(Token::LBrace) => {
                    self.i += 1;
                    break;
                }
                Some(t) => {
                    push_token_text(&mut prelude, t);
                    self.i += 1;
                }
            }
        }
        let prelude = prelude.trim().to_string();

        if name.eq_ignore_ascii_case(ident::MEDIA) {
            // Nested media rules are conjunctive (CSS Conditional Rules), not
            // an override of the outer query -- each level kept as its own
            // clause, see `MediaQuery`'s doc for why not a combined string.
            let effective = match outer_media {
                Some(outer) => MediaQuery::nested(outer, prelude),
                None => MediaQuery::new(prelude),
            };
            self.parse_rule_list(
                sheet,
                Some(&effective),
                outer_container,
                /*top_level=*/ false,
            );
            return;
        }
        if name.eq_ignore_ascii_case("container") {
            // Unlike `@media`, nested `@container` blocks don't chain (v1
            // gap, see `ContainerQuery`'s doc) -- the innermost one simply
            // replaces any outer container query.
            let effective = parse_container_prelude(&prelude);
            self.parse_rule_list(
                sheet,
                outer_media,
                Some(&effective),
                /*top_level=*/ false,
            );
            return;
        }
        if name.eq_ignore_ascii_case("supports") {
            // v1: assume supported; parse the body inline
            self.parse_rule_list(sheet, outer_media, outer_container, false);
            return;
        }
        if name.eq_ignore_ascii_case("starting-style") {
            // its rules as usual, marked: only a starting style sees them
            // (ADR-0108)
            let from = sheet.rules.len();
            self.parse_rule_list(sheet, outer_media, outer_container, false);
            for r in &mut sheet.rules[from..] {
                r.starting = true;
            }
            return;
        }

        // any other block at-rule: capture body text verbatim, skip
        let body = self.consume_block_text();
        sheet.at_rules.push((name.to_string(), prelude, body));
    }

    /// `parent`, when `Some`, is the enclosing style rule's own (already
    /// nesting-resolved) selector list - set only when this rule is nested
    /// inside another one (ADR-0053), `None` for an ordinary top-level rule.
    fn parse_qualified_rule(
        &mut self,
        sheet: &mut Stylesheet,
        media: Option<&MediaQuery>,
        container: Option<&ContainerQuery>,
        parent: Option<&SelectorList>,
    ) {
        let mut prelude = String::new();
        loop {
            match self.peek() {
                None => return, // truncated
                Some(Token::LBrace) => {
                    self.i += 1;
                    break;
                }
                Some(Token::RBrace) => {
                    self.i += 1;
                    return;
                }
                Some(t) => {
                    push_token_text(&mut prelude, t);
                    self.i += 1;
                }
            }
        }
        // Copied out of `self.toks` (not just sliced) so the recursive
        // `parse_block_contents` call below -- which needs `&mut self` for
        // `self.order`/`self.diagnostics` -- doesn't fight the borrow
        // checker over a slice still borrowed from `self.toks`. Rule bodies
        // are small; this is parse-once-per-stylesheet, not a hot path.
        let block: Vec<Token> = consume_balanced_block(self.toks, &mut self.i).to_vec();

        let own_selectors = match parse_selector_list(prelude.trim()) {
            Ok(s) => s,
            Err(e) => {
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Warn,
                    "css.parser",
                    format!(
                        "dropping rule with an unparseable selector {:?}: {}",
                        prelude.trim(),
                        e.0
                    ),
                ));
                return; // invalid selector: drop the whole rule
            }
        };
        let resolved = match parent {
            Some(p) => resolve_nesting(p, &own_selectors),
            None => own_selectors,
        };

        let order = self.order;
        self.order += 1;
        let decls = self.parse_block_contents(&block, &resolved, media, container, sheet);
        if !decls.is_empty() {
            sheet.rules.push(StyleRule {
                selectors: resolved,
                decls,
                source_order: order,
                media: media.cloned(),
                container: container.cloned(),
                starting: false,
            });
        }
    }

    /// Walk one rule's block: declarations and nested style rules (CSS
    /// Nesting, ADR-0053) can be freely interleaved, in any order. A nested
    /// rule's selector is resolved against `own_selectors` (this rule's own,
    /// already-resolved list) via [`resolve_nesting`] and pushed to `sheet`
    /// directly, in encounter order -- so N levels of nesting still end up
    /// as an ordinary flat `Vec<StyleRule>`, with no nesting-awareness
    /// needed anywhere past parsing (cascade matching, specificity
    /// comparison, `rwg-paint`).
    ///
    /// v1 gap: a nested at-rule other than `@container` (`@media` scoped to
    /// this selector, etc.) inside a style rule's block is diagnosed and
    /// skipped rather than parsed -- only `@media`/`@supports` *outside* any
    /// style rule nest today (see `parse_at_rule`).
    fn parse_block_contents(
        &mut self,
        block: &[Token],
        own_selectors: &SelectorList,
        media: Option<&MediaQuery>,
        container: Option<&ContainerQuery>,
        sheet: &mut Stylesheet,
    ) -> Vec<LonghandDecl> {
        let mut decls = Vec::new();
        let mut i = 0usize;
        while i < block.len() {
            while matches!(
                block.get(i),
                Some(Token::Whitespace) | Some(Token::CdoOrCdc)
            ) {
                i += 1;
            }
            let Some(tok) = block.get(i) else { break };
            if let Token::AtKeyword(name) = tok {
                if name.eq_ignore_ascii_case("container") {
                    // Same shape as a nested style rule below: its contents
                    // apply to `own_selectors` (implicitly, no `&` needed),
                    // gated by this container query -- pushed as its own
                    // `StyleRule` rather than merged into this block's own
                    // decls, since only *these* declarations are container-
                    // conditioned.
                    i += 1;
                    let prelude_start = i;
                    let mut depth = 0i32;
                    while i < block.len() {
                        match &block[i] {
                            Token::Function(_) | Token::LParen => depth += 1,
                            Token::RParen => depth = (depth - 1).max(0),
                            Token::LBrace if depth == 0 => break,
                            _ => {}
                        }
                        i += 1;
                    }
                    let prelude = tokens_to_string(&block[prelude_start..i]);
                    i += 1; // consume '{'
                    let inner = consume_balanced_block(block, &mut i).to_vec();
                    let effective = parse_container_prelude(&prelude);
                    let order = self.order;
                    self.order += 1;
                    let nested_decls = self.parse_block_contents(
                        &inner,
                        own_selectors,
                        media,
                        Some(&effective),
                        sheet,
                    );
                    if !nested_decls.is_empty() {
                        sheet.rules.push(StyleRule {
                            selectors: own_selectors.clone(),
                            decls: nested_decls,
                            source_order: order,
                            media: media.cloned(),
                            container: Some(effective),
                            starting: false,
                        });
                    }
                    continue;
                }
                if name.eq_ignore_ascii_case("starting-style") {
                    // `.x { @starting-style { opacity: 0 } }`: this rule's
                    // own selectors, and any rule nested deeper, marked
                    // (ADR-0108)
                    i += 1;
                    while i < block.len() && block[i] != Token::LBrace {
                        i += 1;
                    }
                    i += 1; // consume '{'
                    let inner = consume_balanced_block(block, &mut i).to_vec();
                    let from = sheet.rules.len();
                    let order = self.order;
                    self.order += 1;
                    let nested_decls =
                        self.parse_block_contents(&inner, own_selectors, media, container, sheet);
                    if !nested_decls.is_empty() {
                        sheet.rules.push(StyleRule {
                            selectors: own_selectors.clone(),
                            decls: nested_decls,
                            source_order: order,
                            media: media.cloned(),
                            container: container.cloned(),
                            starting: false,
                        });
                    }
                    for r in &mut sheet.rules[from..] {
                        r.starting = true;
                    }
                    continue;
                }
                self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Warn,
                    "css.parser",
                    format!("nested @{name} inside a style rule isn't supported yet; skipped"),
                ));
                i += 1;
                skip_at_rule_body(block, &mut i);
                continue;
            }
            // Scan for this statement's top-level terminator: `;` means a
            // declaration, `{` means a nested rule. `()`/`[]` nesting is
            // tracked so `rgba(...)`/`:not(...)` can't be mistaken for one.
            let start = i;
            let mut depth = 0i32;
            let mut found_brace = false;
            while i < block.len() {
                match &block[i] {
                    Token::Function(_) | Token::LParen => depth += 1,
                    Token::RParen => depth = (depth - 1).max(0),
                    Token::LBracket => depth += 1,
                    Token::RBracket => depth = (depth - 1).max(0),
                    Token::Semicolon if depth == 0 => break,
                    Token::LBrace if depth == 0 => {
                        found_brace = true;
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            if found_brace {
                let prelude = tokens_to_string(&block[start..i]);
                i += 1; // consume '{'
                let inner = consume_balanced_block(block, &mut i).to_vec();
                match parse_selector_list(prelude.trim()) {
                    Ok(child_selectors) => {
                        let resolved = resolve_nesting(own_selectors, &child_selectors);
                        let order = self.order;
                        self.order += 1;
                        let nested_decls =
                            self.parse_block_contents(&inner, &resolved, media, container, sheet);
                        if !nested_decls.is_empty() {
                            sheet.rules.push(StyleRule {
                                selectors: resolved,
                                decls: nested_decls,
                                source_order: order,
                                media: media.cloned(),
                                container: container.cloned(),
                                starting: false,
                            });
                        }
                    }
                    Err(e) => {
                        self.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                            rwg_diagnostics::DiagnosticLevel::Warn,
                            "css.parser",
                            format!(
                                "dropping nested rule with an unparseable selector {:?}: {}",
                                prelude.trim(),
                                e.0
                            ),
                        ));
                    }
                }
            } else {
                let decl_toks = &block[start..i];
                if i < block.len() {
                    i += 1; // consume ';'
                }
                parse_one_declaration(decl_toks, &mut decls);
            }
        }
        decls
    }

    /// consume a `{ ... }` block (opening brace already eaten) and return its text
    fn consume_block_text(&mut self) -> String {
        let mut out = String::new();
        let mut depth = 1;
        while let Some(t) = self.toks.get(self.i) {
            self.i += 1;
            match t {
                Token::LBrace => {
                    depth += 1;
                    out.push('{');
                }
                Token::RBrace => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    out.push('}');
                }
                other => push_token_text(&mut out, other),
            }
        }
        out
    }
}

fn parse_import_prelude(tokens: &[Token<'_>]) -> Option<ImportRule> {
    let mut i = 0;
    let mut next = || {
        while matches!(tokens.get(i), Some(Token::Whitespace)) {
            i += 1;
        }
        let token = tokens.get(i);
        i += 1;
        token
    };
    let url = match next()? {
        Token::Url(url) | Token::QuotedString(url) => url.to_string(),
        Token::Function(name) if name.eq_ignore_ascii_case(ident::URL) => {
            let Token::QuotedString(url) = next()? else {
                return None;
            };
            let url = url.to_string();
            if !matches!(next(), Some(Token::RParen)) {
                return None;
            }
            url
        }
        _ => return None,
    };
    let rest = tokens_to_string(&tokens[i..]).trim().to_string();
    (!url.is_empty()).then(|| ImportRule {
        url,
        media: (!rest.is_empty()).then(|| MediaQuery::new(rest)),
    })
}

/// Consume a balanced `{ ... }` block from `toks[*i]` onward, where
/// `toks[*i]` is the token right after the opening `{` (already consumed by
/// the caller). Tracks `()`/`[]` nesting too, so a `rgba(...)`/`:is(...)`
/// inside can't be mistaken for an unmatched brace and end the block early.
/// Returns the block's own tokens (closing `}` excluded) and advances `*i`
/// past the closing `}` (or to the end, on unterminated input).
fn consume_balanced_block<'a, 'i>(toks: &'a [Token<'i>], i: &mut usize) -> &'a [Token<'i>] {
    let start = *i;
    let mut brace = 1i32;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut closed = false;
    while let Some(t) = toks.get(*i) {
        *i += 1;
        match t {
            Token::Function(_) | Token::LParen => paren += 1,
            Token::RParen => paren = (paren - 1).max(0),
            Token::LBracket => bracket += 1,
            Token::RBracket => bracket = (bracket - 1).max(0),
            Token::LBrace => brace += 1,
            Token::RBrace => {
                brace -= 1;
                if brace == 0 && paren == 0 && bracket == 0 {
                    closed = true;
                    break;
                }
            }
            _ => {}
        }
    }
    let end = if closed { *i - 1 } else { *i };
    &toks[start..end]
}

/// Skip an at-rule's body while inside [`RuleParser::parse_block_contents`]
/// (a nested at-rule there isn't parsed, ADR-0053's v1 gap) -- `;`-terminated
/// like `@import`, or a balanced `{ ... }` block like `@media`. Advances `*i`
/// past whichever terminates it, so the surrounding block keeps parsing
/// correctly afterward instead of getting lost.
fn skip_at_rule_body(block: &[Token], i: &mut usize) {
    let mut depth = 0i32;
    while let Some(t) = block.get(*i) {
        match t {
            Token::Function(_) | Token::LParen => depth += 1,
            Token::RParen => depth = (depth - 1).max(0),
            Token::LBracket => depth += 1,
            Token::RBracket => depth = (depth - 1).max(0),
            Token::Semicolon if depth == 0 => {
                *i += 1;
                return;
            }
            Token::LBrace if depth == 0 => {
                *i += 1;
                consume_balanced_block(block, i);
                return;
            }
            _ => {}
        }
        *i += 1;
    }
}

/// Split a declaration block's token slice on top-level `;`, parse each
/// `ident : value [!important]`.
fn parse_declaration_block_tokens(block: &[Token], out: &mut Vec<LonghandDecl>) {
    let mut i = 0;
    while i < block.len() {
        // find end of this declaration (top-level ';')
        let start = i;
        let mut depth = 0;
        while i < block.len() {
            match &block[i] {
                Token::LParen | Token::Function(_) | Token::LBracket | Token::LBrace => depth += 1,
                Token::RParen | Token::RBracket | Token::RBrace => {
                    if depth > 0 {
                        depth -= 1;
                    }
                }
                Token::Semicolon if depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
        let decl = &block[start..i];
        i += 1; // skip ';'
        parse_one_declaration(decl, out);
    }
}

fn parse_one_declaration(decl: &[Token], out: &mut Vec<LonghandDecl>) {
    // trim leading whitespace
    let mut j = 0;
    while matches!(decl.get(j), Some(Token::Whitespace)) {
        j += 1;
    }
    let name = match decl.get(j) {
        Some(Token::Ident(s)) => s.to_string(),
        _ => return,
    };
    j += 1;
    while matches!(decl.get(j), Some(Token::Whitespace)) {
        j += 1;
    }
    if !matches!(decl.get(j), Some(Token::Colon)) {
        return;
    }
    j += 1;
    let value_toks = &decl[j..];

    // detect trailing !important
    let (value_toks, important) = strip_important(value_toks);

    let value_src = if crate::system_colors::takes_colors(&name) {
        system_colors_as_calls(value_toks)
    } else {
        tokens_to_string(value_toks)
    };
    if value_src.trim().is_empty() {
        return;
    }
    parse_declaration(&name, value_src.trim(), important, out);
}

fn strip_important<'a, 'i>(toks: &'a [Token<'i>]) -> (&'a [Token<'i>], bool) {
    // scan from the end for `!` `important`, tolerating interior whitespace
    let mut end = toks.len();
    while end > 0 && matches!(toks[end - 1], Token::Whitespace) {
        end -= 1;
    }
    let mut idx_bang = None;
    for k in (0..end).rev() {
        match &toks[k] {
            Token::Whitespace => continue,
            Token::Ident(id) if id.eq_ignore_ascii_case("important") => {
                // find preceding '!'
                let mut m = k;
                while m > 0 {
                    m -= 1;
                    match &toks[m] {
                        Token::Whitespace => continue,
                        Token::Delim('!') => {
                            idx_bang = Some(m);
                        }
                        _ => {}
                    }
                    break;
                }
                break;
            }
            _ => break,
        }
    }
    if let Some(m) = idx_bang {
        (&toks[..m], true)
    } else {
        (toks, false)
    }
}

/// [`tokens_to_string`], a system colour keyword written as the call that
/// gives it (`AccentColor` -> `sys-color(accentcolor)`, ADR-0257), so it
/// resolves at cascade time with the document's palette.
fn system_colors_as_calls(toks: &[Token]) -> String {
    let mut s = String::new();
    // inside `sys-color(...)` itself a name is its argument: depth of it
    let mut inside = 0u32;
    for t in toks {
        match t {
            Token::Function(f)
                if inside > 0 || f.eq_ignore_ascii_case(crate::system_colors::FUNCTION) =>
            {
                inside += 1;
                push_token_text(&mut s, t);
            }
            Token::LParen if inside > 0 => {
                inside += 1;
                push_token_text(&mut s, t);
            }
            Token::RParen if inside > 0 => {
                inside -= 1;
                push_token_text(&mut s, t);
            }
            Token::Ident(id)
                if inside == 0
                    && let Some(name) = crate::system_colors::keyword(id) =>
            {
                s.push_str(crate::system_colors::FUNCTION);
                s.push('(');
                s.push_str(name);
                s.push(')');
            }
            _ => push_token_text(&mut s, t),
        }
    }
    s.trim().to_string()
}

/// Re-serialize a token slice to a source-ish string. Whitespace tokens become a
/// single space; good enough for value re-parsing and `font-family`.
pub fn tokens_to_string(toks: &[Token]) -> String {
    let mut s = String::new();
    for t in toks {
        push_token_text(&mut s, t);
    }
    s.trim().to_string()
}

/// CSSOM's "serialize an identifier": a leading digit (or `-` and a digit)
/// and control characters as hex escapes, anything not a name character
/// with a backslash, NUL as U+FFFD.
fn push_ident(s: &mut String, name: &str) {
    let first = name.chars().next();
    for (i, c) in name.chars().enumerate() {
        let hex = |s: &mut String| s.push_str(&format!("\\{:x} ", c as u32));
        match c {
            '\0' => s.push('\u{FFFD}'),
            '\u{1}'..='\u{1f}' | '\u{7f}' => hex(s),
            '0'..='9' if i == 0 || (i == 1 && first == Some('-')) => hex(s),
            '-' if i == 0 && name.len() == 1 => s.push_str("\\-"),
            c if c as u32 >= 0x80 || c == '-' || c == '_' || c.is_ascii_alphanumeric() => s.push(c),
            c => {
                s.push('\\');
                s.push(c);
            }
        }
    }
}

fn push_token_text(s: &mut String, t: &Token) {
    match t {
        // names serialize escaped, so text built from tokens tokenizes back
        // to the same tokens (ADR-0125): `#\31 23` stays an ID
        Token::Ident(x) => push_ident(s, x),
        Token::AtKeyword(x) => {
            s.push('@');
            push_ident(s, x);
        }
        Token::Hash { name, id_like } => {
            s.push('#');
            if *id_like {
                push_ident(s, name);
            } else {
                s.push_str(name); // `#123`: a colour, name characters only
            }
        }
        Token::QuotedString(x) => {
            s.push('"');
            for c in x.chars() {
                match c {
                    '"' | '\\' => {
                        s.push('\\');
                        s.push(c);
                    }
                    '\n' => s.push_str("\\a "),
                    _ => s.push(c),
                }
            }
            s.push('"');
        }
        Token::Url(x) => {
            s.push_str("url(");
            if x.chars()
                .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '"' | '\'' | '\\'))
            {
                push_token_text(s, &Token::QuotedString(x.clone()));
            } else {
                s.push_str(x);
            }
            s.push(')');
        }
        Token::Function(x) => {
            s.push_str(x);
            s.push('(');
        }
        Token::Number { value, int } => {
            if *int {
                s.push_str(&format!("{}", *value as i64));
            } else {
                s.push_str(&format!("{value}"));
            }
        }
        Token::Percentage(p) => s.push_str(&format!("{p}%")),
        Token::Dimension { value, unit } => {
            s.push_str(&format!("{value}"));
            s.push_str(unit);
        }
        Token::Delim(c) => s.push(*c),
        Token::Whitespace => s.push(' '),
        Token::Colon => s.push(':'),
        Token::Semicolon => s.push(';'),
        Token::Comma => s.push(','),
        Token::LBrace => s.push('{'),
        Token::RBrace => s.push('}'),
        Token::LParen => s.push('('),
        Token::RParen => s.push(')'),
        Token::LBracket => s.push('['),
        Token::RBracket => s.push(']'),
        Token::CdoOrCdc => {}
        Token::Eof => {}
    }
}

#[cfg(test)]
mod tests;
