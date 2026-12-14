//! The `content` property of a `::before` / `::after` / `::marker`
//! pseudo-element (ADR-0180). It stays raw text in the style (it is read
//! only for pseudo-elements); [`parse_content`] turns it into the parts the
//! engine puts together.

use crate::tokenizer::{Token, tokenize};

/// One part of a `content` value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContentItem {
    /// A string, as written (escapes resolved).
    Text(String),
    /// `attr(name)`: the owner element's attribute, `""` when unset.
    Attr(String),
    /// `open-quote` / `close-quote` (ADR-0266): the quotation marks of
    /// the owner's language and nesting
    OpenQuote,
    CloseQuote,
}

/// The parts of a `content` value, in order. `None` for `none`, `normal`,
/// an empty value or one this doesn't model (`counter()`, `url()`): the
/// pseudo-element then isn't generated, as when the declaration is
/// invalid. `no-open-quote` / `no-close-quote` generate nothing.
pub fn parse_content(raw: &str) -> Option<Vec<ContentItem>> {
    let toks = tokenize(raw);
    let mut out = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Token::Whitespace => {}
            Token::QuotedString(s) => out.push(ContentItem::Text(s.to_string())),
            Token::Ident(q) if q.eq_ignore_ascii_case("open-quote") => {
                out.push(ContentItem::OpenQuote);
            }
            Token::Ident(q) if q.eq_ignore_ascii_case("close-quote") => {
                out.push(ContentItem::CloseQuote);
            }
            Token::Ident(q)
                if q.eq_ignore_ascii_case("no-open-quote")
                    || q.eq_ignore_ascii_case("no-close-quote") =>
            {
                out.push(ContentItem::Text(String::new()));
            }
            Token::Function(f) if f.eq_ignore_ascii_case("attr") => {
                // `attr(` ident `)`, whitespace allowed inside
                let mut name = None;
                i += 1;
                while let Some(t) = toks.get(i) {
                    match t {
                        Token::Whitespace => {}
                        Token::Ident(n) if name.is_none() => {
                            name = Some(n.to_ascii_lowercase());
                        }
                        Token::RParen => break,
                        _ => return None,
                    }
                    i += 1;
                }
                if !matches!(toks.get(i), Some(Token::RParen)) {
                    return None;
                }
                out.push(ContentItem::Attr(name?));
            }
            _ => return None,
        }
        i += 1;
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_attr() {
        assert_eq!(
            parse_content(r#""a" attr(data-x) 'b\"c'"#),
            Some(vec![
                ContentItem::Text("a".into()),
                ContentItem::Attr("data-x".into()),
                ContentItem::Text("b\"c".into()),
            ])
        );
        assert_eq!(
            parse_content("attr( Title )"),
            Some(vec![ContentItem::Attr("title".into())])
        );
        assert_eq!(
            parse_content(r#""""#),
            Some(vec![ContentItem::Text(String::new())])
        );
    }

    #[test]
    fn what_generates_nothing() {
        for v in [
            "none",
            "normal",
            "",
            "counter(c)",
            "url(a.png)",
            "attr()",
            "attr(a b)",
            "\"a\" 3",
        ] {
            assert_eq!(parse_content(v), None, "{v}");
        }
    }

    #[test]
    fn quotes() {
        assert_eq!(
            parse_content(r#"open-quote "x" CLOSE-QUOTE"#),
            Some(vec![
                ContentItem::OpenQuote,
                ContentItem::Text("x".into()),
                ContentItem::CloseQuote,
            ])
        );
        assert_eq!(
            parse_content("no-open-quote"),
            Some(vec![ContentItem::Text(String::new())])
        );
    }
}
