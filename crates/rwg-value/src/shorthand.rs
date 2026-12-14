//! Sciter-style shorthand attribute tokens (`.class`, `#id`, `|type`,
//! `(name)`, and rwg's own `^key` addition), shared between two otherwise
//! unrelated parsers that both need the exact same sigil-to-attribute
//! mapping: `rwg-dom`'s HTML tokenizer (`<input|checkbox(xxx)>` /
//! `<div .foo #bar>` in literal markup) and the JSX tag-shorthand splitter
//! (`<div#id.cls>` in a JSX literal, compiled by `rwg-rquickjs-sys`'s native
//! parser then resolved at runtime by `rwg-script`'s prelude). Living here
//! rather than in `rwg-dom` (the natural semantic home, but `rwg-script` is
//! deliberately dependency-free of it - "host-agnostic: DOM access via the
//! `BindingHost` trait") or a new crate (both already depend on this one):
//! the actual parsing logic used to be hand-duplicated in each, one in Rust
//! and one as a JS regex, and had already drifted (this crate's own `^key`
//! addition existed on one side only until this module).
//!
//! HTML's tokenizer and JSX's splitter use these building blocks
//! differently, so this module doesn't try to impose one shared "whole tag"
//! entry point: HTML already reads its tag name separately before any
//! shorthand suffix and interleaves shorthand tokens with ordinary
//! `key=value` attributes ([`parse_shorthand_token`]/[`is_shorthand_sigil`]
//! alone cover that), while JSX's tag string is always base-name-then-
//! shorthand-run in one contiguous piece with no ordinary attributes mixed
//! in ([`split_tag`] covers that whole shape).

use crate::names::ident;
/// What one shorthand token means once parsed.
#[derive(Clone, Debug, PartialEq)]
pub enum ShorthandEffect {
    /// `.name` - repeatable, unlike every other token here: real HTML/CSS
    /// `class` is itself a space-separated set, so a caller collects these
    /// across possibly several tokens and merges them into one `class`
    /// value at the end, rather than treating each as its own attribute.
    Class(String),
    /// `#name` -> `("id", name)`, `|name` -> `("type", name)`, `(name)` ->
    /// `("name", name)`, `^name` -> `("key", name)` - each sets a single-
    /// valued attribute; unlike `Class`, a second occurrence of the same
    /// key is the caller's problem to resolve (both call sites use
    /// first-occurrence-wins, but that's a caller policy, not this
    /// module's).
    Attr(&'static str, String),
}

/// Is `c` the first byte of a shorthand token? Callers peek one byte before
/// deciding whether to route into [`parse_shorthand_token`] instead of their
/// own ordinary attribute/token parsing.
pub fn is_shorthand_sigil(c: u8) -> bool {
    matches!(c, b'.' | b'#' | b'|' | b'^' | b'(')
}

/// The identifier charset for a shorthand token's own name: ASCII
/// alphanumeric, `-`, `_`, `:` - the same set `rwg-dom`'s own tag/attribute
/// name reader uses.
fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b':'
}

/// Parse one shorthand token starting at byte offset `pos` in `s`. `None`
/// for an out-of-bounds `pos` *or* a `s[pos]` that isn't a recognized sigil -
/// deliberately tolerant of both, not just the first: `rwg-dom`'s
/// tokenizer always peeks [`is_shorthand_sigil`] before calling (so for it,
/// only the bounds check ever matters), but [`split_tag`] does not - it
/// calls this in a loop with no separate peek, relying on a graceful `None`
/// to stop at the first unrecognized trailing byte rather than looping
/// forever or panicking on genuinely malformed input (an earlier version of
/// this function asserted the sigil was already valid, which crashed
/// exactly that call site in debug builds - caught by a tarpaulin coverage
/// gap that turned out to mean something, not the usual false negative
/// here). Returns the byte offset just past the consumed token and what it
/// means.
///
/// `(name)` reads up to the closing `)` (or the end of `s`, if unterminated -
/// malformed input isn't rejected, just consumed as far as it can go);
/// every other sigil reads a plain `is_name_byte` run, which may be empty
/// (`.` alone, or `#` immediately followed by another sigil/whitespace) -
/// callers ignore an empty `Class`/`Attr` name rather than erroring.
pub fn parse_shorthand_token(s: &[u8], pos: usize) -> Option<(usize, ShorthandEffect)> {
    let sigil = *s.get(pos)?;
    let mut p = pos + 1;
    if sigil == b'(' {
        let start = p;
        while p < s.len() && s[p] != b')' {
            p += 1;
        }
        let name = String::from_utf8_lossy(&s[start..p]).into_owned();
        if p < s.len() {
            p += 1; // ')'
        }
        return Some((p, ShorthandEffect::Attr(ident::NAME, name)));
    }
    let start = p;
    while p < s.len() && is_name_byte(s[p]) {
        p += 1;
    }
    let name = String::from_utf8_lossy(&s[start..p]).into_owned();
    let effect = match sigil {
        b'.' => ShorthandEffect::Class(name),
        b'#' => ShorthandEffect::Attr(ident::ID, name),
        b'|' => ShorthandEffect::Attr(ident::TYPE, name),
        b'^' => ShorthandEffect::Attr(ident::KEY, name),
        _ => return None,
    };
    Some((p, effect))
}

/// Split a whole JSX-style tag shorthand string - `"div#id.cls"`,
/// `"input|checkbox(xxx)"`, or a bare `".foo"` (no base name; defaults to
/// `"div"`, matching the JSX prelude's own long-standing convention) - into
/// a base tag name and its resolved attributes.
///
/// The no-base-name case (`s` starts directly with a sigil) only actually
/// arises through the real JSX-tokenizer call path when the tag is `.`/`#`/
/// `|`-led - `^`/`(` can't lead (or appear anywhere) in a JSX tag string at
/// all, since `jsx_is_name_char` (quickjs.c) doesn't accept them, so a
/// leading `^`/`(` fails to tokenize as a tag name and is a JS syntax error
/// before this function ever runs. Realistically it's `<.foo>text</.foo>`:
/// an Emmet-style shorthand for "just give me a `div` with this class," the
/// same convenience Emmet and some lightweight templating tools offer for
/// `.foo` -> `<div class="foo"></div>`. `<#id>` is the symmetric case;
/// `<|type>` alone is reachable but not something anyone would meaningfully
/// write (a bare `type` attribute on a `div` does nothing).
///
/// Every `.name` token is
/// merged into one space-joined trailing `("class", "...")` entry (dropped
/// entirely if there were none); every other token keeps first-occurrence-
/// wins among *its own kind* (two `#` tokens: the first wins), but the
/// caller (`__rwg_splitTag`) layers its own "an explicit JSX prop always
/// wins over its shorthand form" policy on top - that precedence is JSX-
/// specific, not encoded here.
///
/// `rwg-dom`'s HTML tokenizer does **not** use this - it already reads the
/// tag name separately (before any shorthand suffix even starts) and
/// interleaves shorthand tokens with ordinary attributes, neither of which
/// this whole-string function's shape accommodates.
pub fn split_tag(s: &str) -> (String, Vec<(String, String)>) {
    let bytes = s.as_bytes();
    let mut pos = 0;
    while pos < bytes.len() && is_name_byte(bytes[pos]) {
        pos += 1;
    }
    let base = if pos == 0 {
        ident::DIV.to_string()
    } else {
        s[..pos].to_string()
    };

    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut classes: Vec<String> = Vec::new();
    while pos < bytes.len() {
        let Some((next, effect)) = parse_shorthand_token(bytes, pos) else {
            break; // unrecognized trailing byte -- stop rather than loop forever
        };
        pos = next;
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
    if !classes.is_empty() {
        attrs.push((ident::CLASS.to_string(), classes.join(" ")));
    }
    (base, attrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_tag_stops_gracefully_at_an_unrecognized_trailing_byte() {
        // A tarpaulin coverage gap on this exact `break` (see split_tag)
        // turned out to mean something real: parse_shorthand_token used to
        // `debug_assert!` that its caller had already peeked a valid sigil,
        // which split_tag's own loop never does by design (it relies on a
        // graceful `None` to stop here) -- so this panicked in every debug
        // build instead of gracefully truncating, and no existing test
        // happened to feed split_tag anything with trailing junk to catch
        // it. `!` after `#id` is not a valid shorthand sigil or name byte.
        assert_eq!(
            split_tag("div#id!"),
            (
                "div".to_string(),
                vec![("id".to_string(), "id".to_string())]
            )
        );
    }

    #[test]
    fn parses_each_sigil() {
        assert_eq!(
            parse_shorthand_token(b".foo", 0),
            Some((4, ShorthandEffect::Class("foo".into())))
        );
        assert_eq!(
            parse_shorthand_token(b"#bar", 0),
            Some((4, ShorthandEffect::Attr("id", "bar".into())))
        );
        assert_eq!(
            parse_shorthand_token(b"|checkbox", 0),
            Some((9, ShorthandEffect::Attr("type", "checkbox".into())))
        );
        assert_eq!(
            parse_shorthand_token(b"^row-3", 0),
            Some((6, ShorthandEffect::Attr("key", "row-3".into())))
        );
        assert_eq!(
            parse_shorthand_token(b"(xxx)tail", 0),
            Some((5, ShorthandEffect::Attr("name", "xxx".into())))
        );
    }

    #[test]
    fn unterminated_paren_consumes_to_the_end() {
        assert_eq!(
            parse_shorthand_token(b"(xxx", 0),
            Some((4, ShorthandEffect::Attr("name", "xxx".into())))
        );
    }

    #[test]
    fn split_tag_examples() {
        assert_eq!(
            split_tag("input|checkbox(xxx)"),
            (
                "input".to_string(),
                vec![
                    ("type".to_string(), "checkbox".to_string()),
                    ("name".to_string(), "xxx".to_string()),
                ]
            )
        );
        assert_eq!(
            split_tag("div#main.card.active"),
            (
                "div".to_string(),
                vec![
                    ("id".to_string(), "main".to_string()),
                    ("class".to_string(), "card active".to_string()),
                ]
            )
        );
        // no base name -> defaults to "div"
        assert_eq!(
            split_tag(".foo"),
            (
                "div".to_string(),
                vec![("class".to_string(), "foo".to_string())]
            )
        );
        // plain tag, no shorthand at all
        assert_eq!(split_tag("span"), ("span".to_string(), vec![]));
    }

    #[test]
    fn first_id_wins_among_shorthand_tokens() {
        assert_eq!(
            split_tag("div#a#b"),
            ("div".to_string(), vec![("id".to_string(), "a".to_string())])
        );
    }
}
