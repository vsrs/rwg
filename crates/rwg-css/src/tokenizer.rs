//! A pragmatic CSS Syntax Level 3 tokenizer.
//!
//! Not byte-for-byte spec-conformant (no `\` line-continuation edge cases, no
//! scientific notation in dimensions is fine, unicode escapes handled loosely),
//! but covers everything our stylesheet + selector grammar needs. See
//! `../../docs/adrs/ADR-0005.md`.

use rwg_value::names::ident;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub enum Token<'i> {
    /// bare identifier
    Ident(Cow<'i, str>),
    /// `@media`, `@import`, ...  (value excludes the `@`)
    AtKeyword(Cow<'i, str>),
    /// `#id` / `#fff`.  `id_like` is true when the name is a valid identifier.
    Hash {
        name: Cow<'i, str>,
        id_like: bool,
    },
    QuotedString(Cow<'i, str>),
    /// `url(...)` with an unquoted body
    Url(Cow<'i, str>),
    /// ident directly followed by `(`
    Function(Cow<'i, str>),
    Number {
        value: f64,
        int: bool,
    },
    Percentage(f64),
    Dimension {
        value: f64,
        unit: Cow<'i, str>,
    },
    Delim(char),
    Whitespace,
    Colon,
    Semicolon,
    Comma,
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    /// `<!--` / `-->` - emitted so callers can ignore them
    CdoOrCdc,
    Eof,
}

pub struct Tokenizer<'i> {
    src: &'i str,
    pos: usize,
}

fn is_ident_start(c: char) -> bool {
    c == '_' || c.is_ascii_alphabetic() || c as u32 >= 0x80
}
fn is_ident_char(c: char) -> bool {
    is_ident_start(c) || c.is_ascii_digit() || c == '-'
}

impl<'i> Tokenizer<'i> {
    pub fn new(src: &'i str) -> Self {
        Tokenizer { src, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }
    fn peek2(&self) -> Option<char> {
        let mut it = self.src[self.pos..].chars();
        it.next();
        it.next()
    }
    fn peek3(&self) -> Option<char> {
        let mut it = self.src[self.pos..].chars();
        it.next();
        it.next();
        it.next()
    }
    fn starts_with(&self, s: &str) -> bool {
        self.src[self.pos..].starts_with(s)
    }

    fn consume_comments(&mut self) {
        while self.starts_with("/*") {
            self.pos += 2;
            if let Some(end) = self.src[self.pos..].find("*/") {
                self.pos += end + 2;
            } else {
                self.pos = self.src.len();
            }
        }
    }

    fn consume_whitespace(&mut self) -> bool {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\x0c' {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
        self.pos != start
    }

    fn consume_ident_like(&mut self) -> Token<'i> {
        let name = self.consume_name();
        if self.peek() == Some('(') {
            self.pos += 1;
            if name.eq_ignore_ascii_case(ident::URL) {
                // distinguish url( "x" ) [function] from url( x ) [Url token]
                let save = self.pos;
                self.consume_whitespace();
                match self.peek() {
                    Some('"') | Some('\'') => {
                        self.pos = save;
                        return Token::Function(name);
                    }
                    _ => return self.consume_url_body(),
                }
            }
            return Token::Function(name);
        }
        Token::Ident(name)
    }

    /// A name: borrowed from the source unless it has an escape, which
    /// decodes into an owned copy (ADR-0127).
    fn consume_name(&mut self) -> Cow<'i, str> {
        let start = self.pos;
        let mut owned: Option<String> = None;
        while let Some(c) = self.peek() {
            if is_ident_char(c) {
                if let Some(s) = &mut owned {
                    s.push(c);
                }
                self.pos += c.len_utf8();
            } else if self.starts_valid_escape() {
                let s = owned.get_or_insert_with(|| self.src[start..self.pos].to_string());
                self.pos += 1;
                let c = self.consume_escape();
                s.push(c);
            } else {
                break;
            }
        }
        match owned {
            Some(s) => Cow::Owned(s),
            None => Cow::Borrowed(&self.src[start..self.pos]),
        }
    }

    /// At a valid escape: `\` not followed by a newline (CSS Syntax section 4.3.8).
    fn starts_valid_escape(&self) -> bool {
        self.peek() == Some('\\') && !matches!(self.peek2(), Some('\n' | '\r' | '\x0c'))
    }

    /// An escape's code point, the `\` already consumed (CSS Syntax section 4.3.7,
    /// ADR-0125): 1-6 hex digits and one optional whitespace after them, or
    /// else the next code point itself. U+FFFD for 0, a surrogate, a value
    /// past U+10FFFF, or the end of input.
    fn consume_escape(&mut self) -> char {
        match self.peek() {
            Some(c) if c.is_ascii_hexdigit() => {
                let start = self.pos;
                while self.pos - start < 6
                    && matches!(self.peek(), Some(c) if c.is_ascii_hexdigit())
                {
                    self.pos += 1;
                }
                let v = u32::from_str_radix(&self.src[start..self.pos], 16).unwrap_or(0);
                match (self.peek(), self.peek2()) {
                    (Some('\r'), Some('\n')) => self.pos += 2,
                    (Some(' ' | '\t' | '\n' | '\r' | '\x0c'), _) => self.pos += 1,
                    _ => {}
                }
                if v == 0 {
                    '\u{FFFD}'
                } else {
                    char::from_u32(v).unwrap_or('\u{FFFD}')
                }
            }
            Some(c) => {
                self.pos += c.len_utf8();
                c
            }
            None => '\u{FFFD}',
        }
    }

    fn consume_url_body(&mut self) -> Token<'i> {
        self.consume_whitespace();
        let mut out = String::new();
        while let Some(c) = self.peek() {
            match c {
                ')' => {
                    self.pos += 1;
                    break;
                }
                ' ' | '\t' | '\n' | '\r' | '\x0c' => {
                    self.consume_whitespace();
                    if self.peek() == Some(')') {
                        self.pos += 1;
                    }
                    break;
                }
                '\\' => {
                    self.pos += 1;
                    out.push(self.consume_escape());
                }
                _ => {
                    out.push(c);
                    self.pos += c.len_utf8();
                }
            }
        }
        Token::Url(Cow::Owned(out))
    }

    fn consume_string(&mut self, quote: char) -> Token<'i> {
        self.pos += 1; // opening quote
        let mut out = String::new();
        while let Some(c) = self.peek() {
            self.pos += c.len_utf8();
            match c {
                c if c == quote => break,
                '\n' => break, // bad string; be lenient
                '\\' => match self.peek() {
                    // an escaped newline continues the string
                    Some('\n') => self.pos += 1,
                    Some(_) => out.push(self.consume_escape()),
                    None => {}
                },
                _ => out.push(c),
            }
        }
        Token::QuotedString(Cow::Owned(out))
    }

    fn consume_numeric(&mut self) -> Token<'i> {
        let start = self.pos;
        let mut int = true;
        if matches!(self.peek(), Some('+') | Some('-')) {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && matches!(self.peek2(), Some(c) if c.is_ascii_digit()) {
            int = false;
            self.pos += 1;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            // an exponent needs at most `e`, a sign and a digit: look that
            // far, not at the rest of the source - collecting it made every
            // `em` / `ex` a pass over the whole stylesheet (ADR-0124)
            let mut rest = self.src[self.pos..].chars();
            rest.next(); // the e / E
            let next = rest.next();
            let (k, digit) = if matches!(next, Some('+' | '-')) {
                (2, rest.next())
            } else {
                (1, next)
            };
            if digit.is_some_and(|c| c.is_ascii_digit()) {
                int = false;
                self.pos += k;
                while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
        }
        let value: f64 = self.src[start..self.pos].parse().unwrap_or(0.0);

        if self.peek() == Some('%') {
            self.pos += 1;
            return Token::Percentage(value);
        }
        if matches!(self.peek(), Some(c) if is_ident_start(c) || c == '\\') {
            let unit = self.consume_name();
            return Token::Dimension { value, unit };
        }
        Token::Number { value, int }
    }

    fn is_numeric_start(&self) -> bool {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => true,
            Some('.') => matches!(self.peek2(), Some(c) if c.is_ascii_digit()),
            Some('+') | Some('-') => {
                matches!(self.peek2(), Some(c) if c.is_ascii_digit())
                    || (self.peek2() == Some('.')
                        && matches!(self.peek3(), Some(c) if c.is_ascii_digit()))
            }
            _ => false,
        }
    }

    /// Would the next code points start an identifier (CSS Syntax
    /// section 4.3.9): a name-start, `-` followed by one or by `-`, or a valid
    /// escape (after an optional `-`).
    fn is_ident_start_seq(&self) -> bool {
        let mut it = self.src[self.pos..].chars();
        let valid_escape = |second: Option<char>| !matches!(second, Some('\n' | '\r' | '\x0c'));
        match it.next() {
            Some('-') => match it.next() {
                Some(c) if is_ident_start(c) || c == '-' => true,
                Some('\\') => valid_escape(it.next()),
                _ => false,
            },
            Some('\\') => valid_escape(it.next()),
            Some(c) => is_ident_start(c),
            None => false,
        }
    }

    pub fn next_token(&mut self) -> Token<'i> {
        // Skip any run of comments and whitespace. Comments are not whitespace,
        // but a run that contained *any* real whitespace collapses to one
        // `Whitespace` token; a pure comment run produces none.
        let mut saw_ws = false;
        loop {
            if self.starts_with("/*") {
                self.consume_comments();
                continue;
            }
            if self.consume_whitespace() {
                saw_ws = true;
                continue;
            }
            break;
        }
        if saw_ws {
            return Token::Whitespace;
        }

        let c = match self.peek() {
            None => return Token::Eof,
            Some(c) => c,
        };

        match c {
            '"' | '\'' => self.consume_string(c),
            '(' => {
                self.pos += 1;
                Token::LParen
            }
            ')' => {
                self.pos += 1;
                Token::RParen
            }
            '[' => {
                self.pos += 1;
                Token::LBracket
            }
            ']' => {
                self.pos += 1;
                Token::RBracket
            }
            '{' => {
                self.pos += 1;
                Token::LBrace
            }
            '}' => {
                self.pos += 1;
                Token::RBrace
            }
            ',' => {
                self.pos += 1;
                Token::Comma
            }
            ':' => {
                self.pos += 1;
                Token::Colon
            }
            ';' => {
                self.pos += 1;
                Token::Semicolon
            }
            '#' => {
                self.pos += 1;
                // an ID only if what follows starts an identifier: `#123`
                // and `#-1` are hashes (colours) but not IDs (ADR-0125)
                let id_like = self.is_ident_start_seq();
                let name = self.consume_name();
                if name.is_empty() {
                    Token::Delim('#')
                } else {
                    Token::Hash { name, id_like }
                }
            }
            '@' => {
                self.pos += 1;
                if self.is_ident_start_seq() {
                    Token::AtKeyword(self.consume_name())
                } else {
                    Token::Delim('@')
                }
            }
            '+' | '.' if self.is_numeric_start() => self.consume_numeric(),
            '-' => {
                if self.is_numeric_start() {
                    self.consume_numeric()
                } else if self.starts_with("-->") {
                    self.pos += 3;
                    Token::CdoOrCdc
                } else if self.is_ident_start_seq() {
                    self.consume_ident_like()
                } else {
                    self.pos += 1;
                    Token::Delim('-')
                }
            }
            '<' if self.starts_with("<!--") => {
                self.pos += 4;
                Token::CdoOrCdc
            }
            c if c.is_ascii_digit() => self.consume_numeric(),
            // a `\` that isn't a valid escape is a delimiter (ADR-0125)
            c if is_ident_start(c) || (c == '\\' && self.starts_valid_escape()) => {
                self.consume_ident_like()
            }
            _ => {
                self.pos += c.len_utf8();
                Token::Delim(c)
            }
        }
    }
}

/// Collect all tokens (excluding `Eof`). Convenience for tests / small inputs.
pub fn tokenize(src: &str) -> Vec<Token<'_>> {
    let mut t = Tokenizer::new(src);
    let mut out = Vec::new();
    loop {
        match t.next_token() {
            Token::Eof => break,
            tok => out.push(tok),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exponents and units that start with `e` (ADR-0124): the lookahead
    /// is three characters, and `em` / `ex` / a bare `e` stay units.
    #[test]
    fn exponents_and_e_units() {
        let first = |src: &str| tokenize(src).into_iter().next().map(|t| format!("{t:?}"));
        assert_eq!(
            first("1e3"),
            Some("Number { value: 1000.0, int: false }".into())
        );
        assert_eq!(
            first("1E+2"),
            Some("Number { value: 100.0, int: false }".into())
        );
        assert_eq!(
            first("5e-1"),
            Some("Number { value: 0.5, int: false }".into())
        );
        assert!(first("1em").unwrap().contains("unit: \"em\""));
        assert!(first("2ex").unwrap().contains("unit: \"ex\""));
        assert!(
            first("3e").unwrap().contains("unit: \"e\""),
            "no digit: a unit"
        );
        assert!(first("4e+").unwrap().contains("unit: \"e\""));
        // a long tail after the number is no longer read
        let long = format!("1em {}", "a".repeat(100_000));
        assert!(first(&long).unwrap().contains("unit: \"em\""));
    }

    #[test]
    fn basic_rule() {
        let toks = tokenize("a.b > #c { color: #fff; width: 10px }");
        assert_eq!(toks[0], Token::Ident("a".into()));
        assert!(matches!(toks[1], Token::Delim('.')));
        assert_eq!(toks[2], Token::Ident("b".into()));
        assert!(toks.contains(&Token::LBrace));
        assert!(
            toks.iter()
                .any(|t| matches!(t, Token::Hash { name, .. } if name == "c"))
        );
        assert!(toks.iter().any(
            |t| matches!(t, Token::Dimension { value, unit } if *value == 10.0 && unit == "px")
        ));
    }

    #[test]
    fn numbers_units_percent() {
        assert_eq!(
            tokenize("0")[0],
            Token::Number {
                value: 0.0,
                int: true
            }
        );
        assert_eq!(
            tokenize("1.5")[0],
            Token::Number {
                value: 1.5,
                int: false
            }
        );
        assert_eq!(tokenize("50%")[0], Token::Percentage(50.0));
        assert_eq!(
            tokenize("-2em")[0],
            Token::Dimension {
                value: -2.0,
                unit: "em".into()
            }
        );
    }

    #[test]
    fn strings_and_urls() {
        assert_eq!(tokenize("\"hi\"")[0], Token::QuotedString("hi".into()));
        assert_eq!(tokenize("url(a/b.png)")[0], Token::Url("a/b.png".into()));
        assert_eq!(tokenize("url( x.png )")[0], Token::Url("x.png".into()));
        assert!(matches!(tokenize("url('x')")[0], Token::Function(ref n) if n == "url"));
    }

    #[test]
    fn functions_and_at() {
        assert!(matches!(tokenize("rgb(1,2,3)")[0], Token::Function(ref n) if n == "rgb"));
        assert_eq!(tokenize("@media")[0], Token::AtKeyword("media".into()));
    }

    #[test]
    fn comments_and_ws_collapse() {
        let toks = tokenize("a /* x */  b");
        assert_eq!(toks[0], Token::Ident("a".into()));
        assert_eq!(toks[1], Token::Whitespace);
        assert_eq!(toks[2], Token::Ident("b".into()));
    }

    #[test]
    fn every_punctuation_token() {
        let toks = tokenize("(){}[]:;,");
        assert_eq!(
            toks,
            vec![
                Token::LParen,
                Token::RParen,
                Token::LBrace,
                Token::RBrace,
                Token::LBracket,
                Token::RBracket,
                Token::Colon,
                Token::Semicolon,
                Token::Comma,
            ]
        );
    }

    #[test]
    fn hash_id_like_vs_delim() {
        assert!(
            matches!(tokenize("#name")[0], Token::Hash { ref name, id_like } if name == "name" && id_like)
        );
        // a digit-leading hash is a Hash (a colour), not id_like (ADR-0125)
        assert!(
            matches!(tokenize("#123")[0], Token::Hash { ref name, id_like } if name == "123" && !id_like)
        );
        // `#` with nothing name-like after -> Delim
        assert_eq!(tokenize("# ")[0], Token::Delim('#'));
        assert_eq!(tokenize("#")[0], Token::Delim('#'));
    }

    /// ADR-0125: which hashes are IDs, and escapes decoded in names,
    /// strings and `url()`.
    #[test]
    fn hash_ids_and_escapes() {
        let hash = |src: &str| match tokenize(src).first() {
            Some(Token::Hash { name, id_like }) => Some((name.to_string(), *id_like)),
            _ => None,
        };
        for id in ["#name", "#_name", "#-name", "#--name"] {
            assert_eq!(hash(id), Some((id[1..].to_string(), true)), "{id}");
        }
        assert_eq!(hash("#123"), Some(("123".into(), false)));
        assert_eq!(hash("#-1"), Some(("-1".into(), false)));
        assert_eq!(hash("#-"), Some(("-".into(), false)));
        assert_eq!(hash(r"#\31 23"), Some(("123".into(), true)), "a hex escape");
        assert_eq!(
            hash("#\\31\r\n23"),
            Some(("123".into(), true)),
            "CRLF after it"
        );
        assert_eq!(hash(r"#a\.b"), Some(("a.b".into(), true)), "a plain escape");
        assert_eq!(
            hash(r"#\0"),
            Some(("\u{FFFD}".into(), true)),
            "NUL is U+FFFD"
        );
        assert_eq!(
            hash(r"#\110000"),
            Some(("\u{FFFD}".into(), true)),
            "past U+10FFFF"
        );
        assert_eq!(
            hash(r"#\D800"),
            Some(("\u{FFFD}".into(), true)),
            "a surrogate"
        );
        // `\` before a newline isn't an escape: no name
        assert_eq!(tokenize("#\\\n")[0], Token::Delim('#'));
        assert!(matches!(&tokenize(r#""\41 B""#)[0], Token::QuotedString(s) if s == "AB"));
        assert!(matches!(&tokenize(r"url(a\20 b)")[0], Token::Url(s) if s == "a b"));
    }

    /// ADR-0127: names are borrowed from the source; one with an escape is
    /// decoded into an owned copy.
    #[test]
    fn names_borrow_unless_escaped() {
        let toks = tokenize(r"div color: 1em #main @media url( 'x' a\.b");
        let borrowed = |t: &Token| match t {
            Token::Ident(c)
            | Token::Function(c)
            | Token::AtKeyword(c)
            | Token::Hash { name: c, .. }
            | Token::Dimension { unit: c, .. } => matches!(c, Cow::Borrowed(_)),
            _ => true,
        };
        let names: Vec<&Token> = toks
            .iter()
            .filter(|t| !matches!(t, Token::Whitespace | Token::Colon | Token::QuotedString(_)))
            .collect();
        let (last, rest) = names.split_last().unwrap();
        assert!(rest.iter().all(|t| borrowed(t)), "{rest:?}");
        assert!(
            matches!(last, Token::Ident(Cow::Owned(s)) if s == "a.b"),
            "{last:?}"
        );
    }

    #[test]
    fn at_keyword_and_bare_at() {
        assert_eq!(tokenize("@import")[0], Token::AtKeyword("import".into()));
        assert_eq!(tokenize("@ x")[0], Token::Delim('@'));
        assert_eq!(tokenize("@")[0], Token::Delim('@'));
    }

    #[test]
    fn cdo_cdc_and_minus_delim() {
        assert_eq!(tokenize("<!--")[0], Token::CdoOrCdc);
        assert_eq!(tokenize("-->")[0], Token::CdoOrCdc);
        assert_eq!(
            &tokenize("a - b")[1..4],
            &[Token::Whitespace, Token::Delim('-'), Token::Whitespace][..]
        );
        assert_eq!(tokenize("<")[0], Token::Delim('<'));
        // `--custom` is an ident (double dash start)
        assert_eq!(tokenize("--custom")[0], Token::Ident("--custom".into()));
        // leading-dash ident
        assert_eq!(tokenize("-webkit")[0], Token::Ident("-webkit".into()));
    }

    #[test]
    fn number_forms() {
        assert_eq!(
            tokenize("+3")[0],
            Token::Number {
                value: 3.0,
                int: true
            }
        );
        assert_eq!(
            tokenize(".5")[0],
            Token::Number {
                value: 0.5,
                int: false
            }
        );
        assert_eq!(
            tokenize("-.25")[0],
            Token::Number {
                value: -0.25,
                int: false
            }
        );
        // exponent -> not int
        assert_eq!(
            tokenize("1e3")[0],
            Token::Number {
                value: 1000.0,
                int: false
            }
        );
        assert_eq!(
            tokenize("2.5e-2")[0],
            Token::Number {
                value: 0.025,
                int: false
            }
        );
        // `+` dimension
        assert_eq!(
            tokenize("+4px")[0],
            Token::Dimension {
                value: 4.0,
                unit: "px".into()
            }
        );
        // trailing `e` with no digits is a unit, not an exponent
        assert!(matches!(&tokenize("3ex")[0], Token::Dimension { unit, .. } if unit == "ex"));
    }

    #[test]
    fn string_escapes_and_bad_string() {
        assert_eq!(tokenize(r#""a\"b""#)[0], Token::QuotedString("a\"b".into()));
        // newline inside a string terminates it leniently
        assert_eq!(tokenize("\"ab\ncd\"")[0], Token::QuotedString("ab".into()));
        // escaped newline is a line continuation (dropped)
        assert_eq!(tokenize("\"a\\\nb\"")[0], Token::QuotedString("ab".into()));
        assert_eq!(
            tokenize("'single'")[0],
            Token::QuotedString("single".into())
        );
    }

    #[test]
    fn name_and_url_escapes() {
        assert_eq!(tokenize(r"a\#b")[0], Token::Ident("a#b".into()));
        assert_eq!(tokenize(r"url(a\)b)")[0], Token::Url("a)b".into()));
        // unterminated url closes at EOF
        assert_eq!(tokenize("url(abc")[0], Token::Url("abc".into()));
    }

    #[test]
    fn unterminated_comment_eats_rest() {
        assert_eq!(
            tokenize("a /* never ends"),
            vec![Token::Ident("a".into()), Token::Whitespace]
        );
    }

    #[test]
    fn pos_advances_and_delim_fallback() {
        let mut t = Tokenizer::new("a~b");
        assert_eq!(t.pos(), 0);
        assert_eq!(t.next_token(), Token::Ident("a".into()));
        assert_eq!(t.pos(), 1);
        assert_eq!(t.next_token(), Token::Delim('~'));
        assert_eq!(t.next_token(), Token::Ident("b".into()));
        assert_eq!(t.next_token(), Token::Eof);
    }
}
