//! A small, permissive HTML/XHTML parser.
//!
//! Not the HTML5 tree-construction algorithm: no adoption agency, no full
//! insertion-mode state machine, limited table fixup. It *is* tolerant of
//! unclosed tags, bad nesting, missing `<html>/<body>`, and raw-text elements.
//! `feature = "html5ever"` (later) can swap in the spec parser.

use rwg_value::names::ident;
use smallvec::SmallVec;

use crate::tree::{Dom, NodeId};

/// Parse a full document into `dom` under its document node. Returns the
/// document node. A `<body>` is synthesized if the markup has none.
pub fn parse_document(dom: &mut Dom, src: &str) -> NodeId {
    let doc = dom.document();
    let mut p = Parser::new(dom, src);
    p.run(doc);
    p.ensure_html_body(doc);
    #[cfg(feature = "table")]
    normalize_table_rows(p.dom, doc);
    doc
}

/// Parse a fragment (e.g. for `innerHTML`) with an optional context element
/// name. Returns a `Fragment` node owning the parsed children.
pub fn parse_fragment(dom: &mut Dom, src: &str, _context: Option<&str>) -> NodeId {
    let frag = dom.create_fragment();
    let mut p = Parser::new(dom, src);
    p.run(frag);
    #[cfg(feature = "table")]
    {
        normalize_table_rows(p.dom, frag);
        if matches!(
            _context,
            Some(ident::TABLE | ident::THEAD | ident::TBODY | ident::TFOOT | ident::TEMPLATE)
        ) {
            normalize_cell_children(p.dom, frag);
        }
    }
    frag
}

/// Wrap direct table/group/template cells in real rows before style matching.
/// This also handles parser fragments; it never changes explicit row groups.
#[cfg(feature = "table")]
pub fn normalize_table_rows(dom: &mut Dom, root: NodeId) {
    let mut pending = vec![root];
    while let Some(root) = pending.pop() {
        let parents: Vec<_> = std::iter::once(root)
            .chain(dom.descendants_iter(root))
            .filter(|&n| {
                dom.node(n).as_element().is_some_and(|e| {
                    matches!(
                        &*e.name,
                        ident::TABLE | ident::THEAD | ident::TBODY | ident::TFOOT | ident::TEMPLATE
                    )
                })
            })
            .collect();
        for parent in parents {
            normalize_cell_children(dom, parent);
            if let Some(content) = dom.template_content(parent) {
                normalize_cell_children(dom, content);
                pending.push(content);
            }
        }
    }
}

#[cfg(feature = "table")]
fn normalize_cell_children(dom: &mut Dom, parent: NodeId) {
    let children: Vec<_> = dom.children(parent).collect();
    let mut row = None;
    for child in children {
        if dom
            .node(child)
            .as_element()
            .is_some_and(|e| matches!(&*e.name, ident::TD | ident::TH))
        {
            let target = *row.get_or_insert_with(|| {
                let tr = dom.create_element(ident::TR);
                dom.insert_before(parent, tr, Some(child));
                tr
            });
            dom.append_child(target, child);
        } else if dom.node(child).as_element().is_some() {
            row = None;
        }
    }
}

const VOID_ELEMENTS: &[&str] = &[
    ident::AREA,
    ident::BASE,
    ident::BR,
    ident::COL,
    ident::EMBED,
    ident::HR,
    ident::IMG,
    ident::INPUT,
    ident::LINK,
    ident::META,
    ident::PARAM,
    ident::SOURCE,
    // rwg: a `<frameset>`'s divider (ADR-0184), never holds content
    ident::SPLITTER,
    ident::TRACK,
    ident::WBR,
];
const RAW_TEXT: &[&str] = &[ident::SCRIPT, ident::STYLE];
// `title` is deliberately *not* RCDATA here (ADR-0058) -- the real HTML spec
// always treats it that way (child tags are literal text, never parsed), but
// rwg wants `<title>` to optionally carry real element children (a custom
// title bar, ADR-0058's "rich content => custom chrome" rule). Trade-off:
// a plain title containing a literal `<`/`>` now needs escaping like any
// other element's text, where RCDATA used to tolerate it verbatim.
const ESCAPABLE_RAW_TEXT: &[&str] = &[ident::TEXTAREA];

pub(crate) fn is_void(name: &str) -> bool {
    VOID_ELEMENTS.contains(&name)
}

/// `<script>` / `<style>` - their text content is serialized verbatim (no
/// entity escaping) by [`Dom::inner_html`](crate::Dom::inner_html).
pub(crate) fn is_raw_text(name: &str) -> bool {
    RAW_TEXT.contains(&name)
}

/// Every HTML element name the engine treats as "standard" - sorted, for
/// `binary_search`. A lowercased tag *not* in this list is an unknown element:
/// the engine may try to upgrade it to a script component (ADR-0032). Missing a
/// rare real tag here is harmless (the resolver just won't find a class).
#[rustfmt::skip]
const KNOWN_HTML_ELEMENTS: &[&str] = &[
    ident::A, ident::ABBR, ident::ADDRESS, ident::AREA, ident::ARTICLE, ident::ASIDE, ident::AUDIO, ident::B, ident::BASE, ident::BDI, ident::BDO,
    ident::BLOCKQUOTE, ident::BODY, ident::BR, ident::BUTTON, ident::CANVAS, ident::CAPTION, ident::CITE, ident::CODE, ident::COL, ident::COLGROUP,
    ident::DATA, ident::DATALIST, ident::DD, ident::DEL, ident::DETAILS, ident::DFN, ident::DIALOG, ident::DIV, ident::DL, ident::DT, ident::EM, ident::EMBED,
    ident::FIELDSET, ident::FIGCAPTION, ident::FIGURE, ident::FOOTER, ident::FORM, ident::FRAMESET, ident::H1, ident::H2, ident::H3, ident::H4, ident::H5, ident::H6,
    ident::HEAD, ident::HEADER, ident::HGROUP, ident::HR, ident::HTML, ident::I, ident::IFRAME, ident::IMG, ident::INPUT, ident::INS, ident::KBD, ident::LABEL,
    ident::LEGEND, ident::LI, ident::LINK, ident::MAIN, ident::MAP, ident::MARK, ident::MENU, ident::META, ident::METER, ident::NAV, ident::NOSCRIPT,
    ident::OBJECT, ident::OL, ident::OPTGROUP, ident::OPTION, ident::OUTPUT, ident::P, ident::PARAM, ident::PICTURE, ident::PRE, ident::PROGRESS,
    ident::Q, ident::RP, ident::RT, ident::RUBY, ident::S, ident::SAMP, ident::SCRIPT, ident::SEARCH, ident::SECTION, ident::SELECT, ident::SLOT, ident::SMALL,
    ident::SOURCE, ident::SPAN, ident::SPLITTER, ident::STRONG, ident::STYLE, ident::SUB, ident::SUMMARY, ident::SUP, ident::TABLE, ident::TBODY, ident::TD,
    ident::TEMPLATE, ident::TEXTAREA, ident::TFOOT, ident::TH, ident::THEAD, ident::TIME, ident::TITLE, ident::TR, ident::TRACK, ident::U, ident::UL,
    ident::VAR, ident::VIDEO, ident::WBR,
];

/// Is `name` (expected already ASCII-lowercase) a standard HTML element? An
/// unknown tag is a candidate for script-component upgrade (ADR-0032).
pub fn is_known_html_element(name: &str) -> bool {
    debug_assert!(
        KNOWN_HTML_ELEMENTS.windows(2).all(|w| w[0] < w[1]),
        "KNOWN_HTML_ELEMENTS must stay sorted for binary_search"
    );
    KNOWN_HTML_ELEMENTS.binary_search(&name).is_ok()
}

/// If opening `open` while `top` is already open, should `top` be auto-closed
/// first? A pragmatic subset of the HTML "generate implied end tags" rules.
fn auto_closes(top: &str, open: &str) -> bool {
    match top {
        ident::P => matches!(
            open,
            ident::ADDRESS
                | ident::ARTICLE
                | ident::ASIDE
                | ident::BLOCKQUOTE
                | ident::DIV
                | ident::DL
                | ident::FIELDSET
                | ident::FIGCAPTION
                | ident::FIGURE
                | ident::FOOTER
                | ident::FORM
                | ident::H1
                | ident::H2
                | ident::H3
                | ident::H4
                | ident::H5
                | ident::H6
                | ident::HEADER
                | ident::HR
                | ident::MAIN
                | ident::NAV
                | ident::OL
                | ident::P
                | ident::PRE
                | ident::SECTION
                | ident::TABLE
                | ident::UL
        ),
        ident::LI => open == ident::LI,
        ident::DD | ident::DT => matches!(open, ident::DD | ident::DT),
        ident::OPTION => matches!(open, ident::OPTION | ident::OPTGROUP),
        ident::OPTGROUP => open == ident::OPTGROUP,
        ident::TR => matches!(open, ident::TR),
        ident::TD | ident::TH => matches!(open, ident::TD | ident::TH | ident::TR),
        ident::THEAD | ident::TBODY | ident::TFOOT => {
            matches!(open, ident::TBODY | ident::TFOOT | ident::THEAD)
        }
        _ => false,
    }
}

struct Parser<'d, 's> {
    dom: &'d mut Dom,
    src: &'s [u8],
    pos: usize,
    /// stack of (node id, lowercase name) - HTML nesting is shallow, so this
    /// stays inline for a typical document and spills only for deep trees.
    open: SmallVec<[(NodeId, String); 12]>,
}

impl<'d, 's> Parser<'d, 's> {
    fn new(dom: &'d mut Dom, src: &'s str) -> Self {
        Parser {
            dom,
            src: src.as_bytes(),
            pos: 0,
            open: SmallVec::new(),
        }
    }

    fn current_parent(&self, root: NodeId) -> NodeId {
        self.open.last().map(|(id, _)| *id).unwrap_or(root)
    }

    fn run(&mut self, root: NodeId) {
        while self.pos < self.src.len() {
            if self.src[self.pos] == b'<' {
                if self.try_comment() || self.try_doctype_or_pi() {
                    continue;
                }
                if self.peek_at(1) == Some(b'/') {
                    self.parse_end_tag(root);
                } else if self.peek_at(1).is_some_and(|c| c.is_ascii_alphabetic()) {
                    self.parse_start_tag(root);
                } else {
                    // stray '<'
                    self.append_text(root, "<");
                    self.pos += 1;
                }
            } else {
                self.parse_text(root);
            }
        }
    }

    fn peek_at(&self, off: usize) -> Option<u8> {
        self.src.get(self.pos + off).copied()
    }

    fn rest(&self) -> &'s [u8] {
        &self.src[self.pos..]
    }

    fn starts_with_ci(&self, s: &str) -> bool {
        let r = self.rest();
        r.len() >= s.len() && r[..s.len()].eq_ignore_ascii_case(s.as_bytes())
    }

    // --- comments / doctype -------------------------------------------

    fn try_comment(&mut self) -> bool {
        if self.starts_with_ci("<!--") {
            self.pos += 4;
            let start = self.pos;
            let end = find_sub(&self.src[self.pos..], b"-->");
            let (text_end, next) = match end {
                Some(i) => (self.pos + i, self.pos + i + 3),
                None => (self.src.len(), self.src.len()),
            };
            let text = lossy(&self.src[start..text_end]);
            let parent = self.current_parent(self.dom.document());
            let c = self.dom.create_comment(text);
            self.dom.append_child(parent, c);
            self.pos = next;
            true
        } else {
            false
        }
    }

    fn try_doctype_or_pi(&mut self) -> bool {
        if self.starts_with_ci("<!doctype") {
            let end = find_byte(&self.src[self.pos..], b'>').map(|i| self.pos + i + 1);
            let end = end.unwrap_or(self.src.len());
            let text = lossy(&self.src[self.pos + 2..end.saturating_sub(1)]);
            let dt = self.dom.node(self.dom.document()).first_child;
            if dt.is_none() {
                let n = self.dom.create_comment(""); // placeholder; DocType kind set below
                // replace kind
                if let Some(node) = self.dom.get_mut(n) {
                    node.kind = crate::tree::NodeKind::DocType(text);
                }
                let doc = self.dom.document();
                self.dom.append_child(doc, n);
            }
            self.pos = end;
            return true;
        }
        if self.starts_with_ci("<!") || self.starts_with_ci("<?") {
            let end = find_byte(&self.src[self.pos..], b'>').map(|i| self.pos + i + 1);
            self.pos = end.unwrap_or(self.src.len());
            return true;
        }
        false
    }

    // --- text ------------------------------------------------------

    fn parse_text(&mut self, root: NodeId) {
        let start = self.pos;
        while self.pos < self.src.len() && self.src[self.pos] != b'<' {
            self.pos += 1;
        }
        let raw = lossy(&self.src[start..self.pos]);
        let decoded = decode_entities(&raw);
        self.append_text(root, &decoded);
    }

    fn append_text(&mut self, root: NodeId, text: &str) {
        if text.is_empty() {
            return;
        }
        let parent = self.current_parent(root);
        // merge with a preceding text node
        if let Some(last) = self.dom.node(parent).last_child
            && let crate::tree::NodeKind::Text(t) = &mut self.dom.node_mut(last).kind
        {
            t.push_str(text);
            return;
        }
        let t = self.dom.create_text(text);
        self.dom.append_child(parent, t);
    }

    // --- tags ----------------------------------------------------

    fn parse_start_tag(&mut self, root: NodeId) {
        self.pos += 1; // '<'
        let name = self.read_name().to_ascii_lowercase();
        let mut attrs: Vec<(String, String)> = Vec::new();
        let mut classes: Vec<String> = Vec::new();
        let mut self_closing = false;

        loop {
            self.skip_ws();
            match self.peek_at(0) {
                None => break,
                Some(b'>') => {
                    self.pos += 1;
                    break;
                }
                Some(b'/') => {
                    self.pos += 1;
                    self_closing = true;
                }
                Some(c) if rwg_value::shorthand::is_shorthand_sigil(c) => {
                    self.read_shorthand_attr(&mut attrs, &mut classes);
                }
                Some(_) => {
                    if let Some((k, v)) = self.read_attribute() {
                        if !k.is_empty() && !attrs.iter().any(|(ek, _)| *ek == k) {
                            attrs.push((k, v));
                        }
                    } else {
                        self.pos += 1; // skip junk
                    }
                }
            }
        }

        if !classes.is_empty() {
            let shorthand = classes.join(" ");
            match attrs.iter_mut().find(|(k, _)| k == ident::CLASS) {
                Some((_, v)) if v.is_empty() => *v = shorthand,
                Some((_, v)) => {
                    v.push(' ');
                    v.push_str(&shorthand);
                }
                None => attrs.push((ident::CLASS.to_string(), shorthand)),
            }
        }

        if name.is_empty() {
            return;
        }

        // implied end tags
        while let Some((_, top)) = self.open.last() {
            if auto_closes(top, &name) {
                self.open.pop();
            } else {
                break;
            }
        }

        let parent = self.current_parent(root);
        let el = self.dom.create_element(&name);
        for (k, v) in attrs {
            self.dom.set_attribute(el, &k, &v);
        }
        self.dom.append_child(parent, el);

        #[cfg(any(feature = "table", feature = "vtree"))]
        if name == ident::TEMPLATE && !self_closing {
            let content = self
                .dom
                .ensure_template_content(el)
                .expect("template element");
            self.open.push((content, name));
            return;
        }

        if self_closing || is_void(&name) {
            return;
        }

        if RAW_TEXT.contains(&name.as_str()) || ESCAPABLE_RAW_TEXT.contains(&name.as_str()) {
            let escapable = ESCAPABLE_RAW_TEXT.contains(&name.as_str());
            self.consume_raw_text(el, &name, escapable);
            return;
        }

        self.open.push((el, name));
    }

    fn parse_end_tag(&mut self, _root: NodeId) {
        self.pos += 2; // '</'
        let name = self.read_name().to_ascii_lowercase();
        // to '>'
        while self.pos < self.src.len() && self.src[self.pos] != b'>' {
            self.pos += 1;
        }
        if self.pos < self.src.len() {
            self.pos += 1;
        }
        if name.is_empty() {
            return;
        }
        // find matching open element; pop down to it. Ignore if not found.
        if let Some(idx) = self.open.iter().rposition(|(_, n)| *n == name) {
            #[cfg(feature = "table")]
            if name == ident::TEMPLATE {
                normalize_cell_children(self.dom, self.open[idx].0);
            }
            self.open.truncate(idx);
        }
    }

    fn consume_raw_text(&mut self, el: NodeId, name: &str, escapable: bool) {
        let close = format!("</{name}");
        let start = self.pos;
        let mut end = self.src.len();
        let mut scan = self.pos;
        while scan < self.src.len() {
            if self.src[scan] == b'<'
                && self.src[scan..].len() >= close.len()
                && self.src[scan..scan + close.len()].eq_ignore_ascii_case(close.as_bytes())
            {
                end = scan;
                break;
            }
            scan += 1;
        }
        let raw = lossy(&self.src[start..end]);
        let text = if escapable {
            decode_entities(&raw)
        } else {
            raw
        };
        if !text.is_empty() {
            let t = self.dom.create_text(text);
            self.dom.append_child(el, t);
        }
        // consume the close tag
        self.pos = end;
        if self.pos < self.src.len() {
            // skip "</name ... >"
            while self.pos < self.src.len() && self.src[self.pos] != b'>' {
                self.pos += 1;
            }
            if self.pos < self.src.len() {
                self.pos += 1;
            }
        }
    }

    // --- lexical helpers ---------------------------------------------

    fn read_name(&mut self) -> String {
        let start = self.pos;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b':' {
                self.pos += 1;
            } else {
                break;
            }
        }
        lossy(&self.src[start..self.pos])
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn read_attribute(&mut self) -> Option<(String, String)> {
        self.skip_ws();
        // name
        let start = self.pos;
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            if c == b'=' || c == b'>' || c == b'/' || c.is_ascii_whitespace() {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        let key = lossy(&self.src[start..self.pos]).to_ascii_lowercase();
        self.skip_ws();
        if self.peek_at(0) != Some(b'=') {
            return Some((key, String::new()));
        }
        self.pos += 1; // '='
        self.skip_ws();
        let val = match self.peek_at(0) {
            Some(q @ (b'"' | b'\'')) => {
                self.pos += 1;
                let s = self.pos;
                while self.pos < self.src.len() && self.src[self.pos] != q {
                    self.pos += 1;
                }
                let v = lossy(&self.src[s..self.pos]);
                if self.pos < self.src.len() {
                    self.pos += 1;
                }
                v
            }
            _ => {
                let s = self.pos;
                while self.pos < self.src.len() {
                    let c = self.src[self.pos];
                    if c == b'>' || c.is_ascii_whitespace() {
                        break;
                    }
                    self.pos += 1;
                }
                lossy(&self.src[s..self.pos])
            }
        };
        Some((key, decode_entities(&val)))
    }

    /// Sciter-style shorthand attribute tokens - the actual sigil-to-
    /// attribute mapping lives in `rwg_value::shorthand` (shared with the
    /// JSX tag-shorthand splitter, `rwg-script`'s prelude); this is just the
    /// HTML-tokenizer-specific plumbing around it: `.name` collects into
    /// `classes` (merged into one `class` value after the whole tag is
    /// parsed - `attrs`'s own dedup would otherwise silently drop every
    /// `.name` past the first), everything else dedups into `attrs` first-
    /// occurrence-wins, the same rule `parse_start_tag` already applies to a
    /// plain duplicate attribute. Each token may appear immediately after
    /// the tag name with no whitespace (`<input|checkbox(xxx)>`) or as its
    /// own whitespace-separated token anywhere else in the tag -
    /// indistinguishable from an ordinary attribute at the call site in
    /// `parse_start_tag`'s loop, which only routes here based on the sigil
    /// byte it already peeked.
    fn read_shorthand_attr(
        &mut self,
        attrs: &mut Vec<(String, String)>,
        classes: &mut Vec<String>,
    ) {
        use rwg_value::shorthand::{ShorthandEffect, parse_shorthand_token};
        let Some((new_pos, effect)) = parse_shorthand_token(self.src, self.pos) else {
            self.pos += 1; // shouldn't happen (caller already peeked a sigil); don't loop forever
            return;
        };
        self.pos = new_pos;
        match effect {
            ShorthandEffect::Class(name) => {
                if !name.is_empty() {
                    classes.push(name);
                }
            }
            ShorthandEffect::Attr(key, value) => {
                if !attrs.iter().any(|(ek, _)| ek == key) {
                    attrs.push((key.to_string(), value));
                }
            }
        }
    }

    // --- post-processing -----------------------------------------

    fn ensure_html_body(&mut self, doc: NodeId) {
        // find <html>
        let html = self.dom.children(doc).find(|&c| {
            self.dom
                .node(c)
                .as_element()
                .is_some_and(|e| e.name == ident::HTML)
        });
        let html = match html {
            Some(h) => h,
            None => {
                // loose top-level content goes into an <html>; the body is
                // sorted out below - a written <body> is kept, not doubled
                let loose: Vec<NodeId> = self.dom.children(doc).collect();
                let html = self.dom.create_element(ident::HTML);
                self.dom.append_child(doc, html);
                for n in loose {
                    self.dom.append_child(html, n);
                }
                html
            }
        };
        // what's in <html> but neither <head> nor <body> belongs to the
        // body, as in browsers: before it to its start, after it to its
        // end, in order - an <html> without a <body> gets one holding all
        let named = |dom: &Dom, n: NodeId, name: &str| {
            dom.node(n).as_element().is_some_and(|e| e.name == name)
        };
        let kids: Vec<NodeId> = self.dom.children(html).collect();
        let body = kids
            .iter()
            .copied()
            .find(|&c| named(self.dom, c, ident::BODY));
        let body = body.unwrap_or_else(|| {
            let b = self.dom.create_element(ident::BODY);
            self.dom.append_child(html, b);
            b
        });
        let first = self.dom.first_child(body);
        let mut before = true;
        for n in kids {
            if n == body {
                before = false;
            } else if !named(self.dom, n, ident::HEAD) {
                if before {
                    self.dom.insert_before(body, n, first);
                } else {
                    self.dom.append_child(body, n);
                }
            }
        }
    }
}

/// The first `title`-named element in the document, in tree order -
/// wherever it actually is, never assumed to be a child of `<head>`
/// (ADR-0058). `<body>` is optional in rwg, and today's `ensure_html_body`
/// sweeps any top-level node that isn't itself `head`/`body` into a
/// synthetic `<body>` - so a bare `<title>...</title>` with no surrounding
/// `<head>` ends up as an ordinary child of `<body>`, not `<head>`. The real
/// `document.title` is defined exactly this same tree-order-anywhere way,
/// for the same reason.
pub fn title_of(dom: &Dom, doc: NodeId) -> Option<NodeId> {
    dom.descendants_iter(doc).find(|&n| {
        dom.node(n)
            .as_element()
            .is_some_and(|e| e.name == ident::TITLE)
    })
}

/// Public helper: the `<body>` of a parsed document, or the document itself.
pub fn body_of(dom: &Dom, doc: NodeId) -> NodeId {
    for h in dom.children(doc) {
        if dom
            .node(h)
            .as_element()
            .is_some_and(|e| e.name == ident::HTML)
        {
            for b in dom.children(h) {
                if dom
                    .node(b)
                    .as_element()
                    .is_some_and(|e| e.name == ident::BODY)
                {
                    return b;
                }
            }
        }
    }
    doc
}

// --- byte utils --------------------------------------------------------

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn find_byte(hay: &[u8], b: u8) -> Option<usize> {
    hay.iter().position(|&x| x == b)
}

fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

// --- entities --------------------------------------------------------

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            // an entity is at most 32 bytes: look for its `;` that far, not
            // through the rest of the text - `a&b&c...` without `;` was
            // quadratic (ADR-0126)
            let window = &bytes[i + 1..(i + 34).min(bytes.len())];
            if let Some(semi) = window.iter().position(|&b| b == b';').map(|p| i + 1 + p) {
                let ent = &s[i + 1..semi];
                if ent.len() <= 32
                    && let Some(ch) = decode_one(ent)
                {
                    out.push(ch);
                    i = semi + 1;
                    continue;
                }
            }
            out.push('&');
            i += 1;
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn decode_one(ent: &str) -> Option<char> {
    if let Some(num) = ent.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(code);
    }
    let i = NAMED_ENTITIES
        .binary_search_by(|(name, _)| name.cmp(&ent))
        .ok()?;
    Some(NAMED_ENTITIES[i].1)
}

/// The named entities the parser knows, sorted by name (byte order - names
/// are case-sensitive, so `lArr` and `larr` are both here) for the binary
/// search in `decode_one`. A curated subset of HTML5's list: markup, spaces,
/// punctuation, currency, arrows, Greek, basic math and a few symbols;
/// `docs/html/support.md` lists it by group, and a test checks the two agree
/// (ADR-0090).
const NAMED_ENTITIES: &[(&str, char)] = &[
    ("Alpha", 'Α'),
    ("Beta", 'Β'),
    ("Chi", 'Χ'),
    ("Dagger", '‡'),
    ("Delta", 'Δ'),
    ("Epsilon", 'Ε'),
    ("Eta", 'Η'),
    ("Gamma", 'Γ'),
    ("Iota", 'Ι'),
    ("Kappa", 'Κ'),
    ("Lambda", 'Λ'),
    ("Mu", 'Μ'),
    ("Nu", 'Ν'),
    ("Omega", 'Ω'),
    ("Omicron", 'Ο'),
    ("Phi", 'Φ'),
    ("Pi", 'Π'),
    ("Prime", '″'),
    ("Psi", 'Ψ'),
    ("Rho", 'Ρ'),
    ("Sigma", 'Σ'),
    ("Tau", 'Τ'),
    ("Theta", 'Θ'),
    ("Upsilon", 'Υ'),
    ("Xi", 'Ξ'),
    ("Zeta", 'Ζ'),
    ("alpha", 'α'),
    ("amp", '&'),
    ("and", '∧'),
    ("ang", '∠'),
    ("apos", '\''),
    ("asymp", '≈'),
    ("bdquo", '„'),
    ("beta", 'β'),
    ("bull", '•'),
    ("cap", '∩'),
    ("cent", '¢'),
    ("check", '✓'),
    ("chi", 'χ'),
    ("clubs", '♣'),
    ("cong", '≅'),
    (ident::COPY, '©'),
    ("crarr", '↵'),
    ("cross", '✗'),
    ("cup", '∪'),
    ("curren", '¤'),
    ("dArr", '⇓'),
    ("dagger", '†'),
    ("darr", '↓'),
    ("deg", '°'),
    ("delta", 'δ'),
    ("diams", '♦'),
    ("divide", '÷'),
    ("empty", '∅'),
    ("emsp", '\u{2003}'),
    ("ensp", '\u{2002}'),
    ("epsilon", 'ε'),
    ("equiv", '≡'),
    ("eta", 'η'),
    ("euro", '€'),
    ("exist", '∃'),
    ("forall", '∀'),
    ("frac12", '½'),
    ("frac14", '¼'),
    ("frac34", '¾'),
    ("frasl", '⁄'),
    ("gamma", 'γ'),
    ("ge", '≥'),
    ("gt", '>'),
    ("hArr", '⇔'),
    ("harr", '↔'),
    ("hearts", '♥'),
    ("hellip", '…'),
    ("iexcl", '¡'),
    ("infin", '∞'),
    ("int", '∫'),
    ("iota", 'ι'),
    ("iquest", '¿'),
    ("isin", '∈'),
    ("kappa", 'κ'),
    ("lArr", '⇐'),
    ("lambda", 'λ'),
    (ident::LANG, '⟨'),
    ("laquo", '«'),
    ("larr", '←'),
    ("lceil", '⌈'),
    ("ldquo", '“'),
    ("le", '≤'),
    ("lfloor", '⌊'),
    ("lowast", '∗'),
    ("loz", '◊'),
    ("lsaquo", '‹'),
    ("lsquo", '‘'),
    ("lt", '<'),
    ("mdash", '—'),
    ("micro", 'µ'),
    ("middot", '·'),
    ("minus", '−'),
    ("mu", 'μ'),
    ("nabla", '∇'),
    ("nbsp", '\u{00A0}'),
    ("ndash", '–'),
    ("ne", '≠'),
    ("ni", '∋'),
    ("not", '¬'),
    ("notin", '∉'),
    ("nu", 'ν'),
    ("oline", '‾'),
    ("omega", 'ω'),
    ("omicron", 'ο'),
    ("oplus", '⊕'),
    ("or", '∨'),
    ("otimes", '⊗'),
    ("para", '¶'),
    ("part", '∂'),
    ("permil", '‰'),
    ("perp", '⊥'),
    ("phi", 'φ'),
    ("pi", 'π'),
    ("plusmn", '±'),
    ("pound", '£'),
    ("prime", '′'),
    ("prod", '∏'),
    ("prop", '∝'),
    ("psi", 'ψ'),
    ("quot", '"'),
    ("rArr", '⇒'),
    ("radic", '√'),
    ("rang", '⟩'),
    ("raquo", '»'),
    ("rarr", '→'),
    ("rceil", '⌉'),
    ("rdquo", '”'),
    ("reg", '®'),
    ("rfloor", '⌋'),
    ("rho", 'ρ'),
    ("rsaquo", '›'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("sdot", '⋅'),
    ("sect", '§'),
    ("shy", '\u{00AD}'),
    ("sigma", 'σ'),
    ("sigmaf", 'ς'),
    ("sim", '∼'),
    ("spades", '♠'),
    ("star", '☆'),
    ("starf", '★'),
    (ident::SUB, '⊂'),
    ("sube", '⊆'),
    ("sum", '∑'),
    (ident::SUP, '⊃'),
    ("sup1", '¹'),
    ("sup2", '²'),
    ("sup3", '³'),
    ("supe", '⊇'),
    ("tau", 'τ'),
    ("there4", '∴'),
    ("theta", 'θ'),
    ("thinsp", '\u{2009}'),
    ("times", '×'),
    ("trade", '™'),
    ("uArr", '⇑'),
    ("uarr", '↑'),
    ("upsilon", 'υ'),
    ("varr", '↕'),
    ("xi", 'ξ'),
    ("yen", '¥'),
    ("zeta", 'ζ'),
    ("zwj", '\u{200D}'),
    ("zwnj", '\u{200C}'),
];

#[cfg(test)]
mod tests;
