//! Raw inline declarations for CSSOM (ADR-0178), not cascade longhands.
//! Streaming scans borrow the attribute and retain no parsed state.

use std::borrow::Cow;

pub(crate) fn whitespace(c: char) -> bool {
    matches!(c, '\u{0009}'..='\u{000d}' | '\u{0020}' | '\u{00a0}' | '\u{1680}' |
        '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' |
        '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(whitespace)
}

pub(crate) fn name(input: &str, camel: bool) -> Cow<'_, str> {
    let name = if camel {
        rwg_value::names::css_property_name(input)
    } else {
        Cow::Borrowed(input)
    };
    if !name.starts_with("--") && (!name.is_ascii() || name.bytes().any(|c| c.is_ascii_uppercase()))
    {
        Cow::Owned(name.to_lowercase())
    } else {
        name
    }
}

pub(crate) struct Declaration<'a> {
    pub name: Cow<'a, str>,
    pub value: &'a str,
    pub important: bool,
}

pub(crate) struct Declarations<'a> {
    text: &'a str,
    position: usize,
}

pub(crate) fn declarations(text: &str) -> Declarations<'_> {
    Declarations { text, position: 0 }
}

impl<'a> Iterator for Declarations<'a> {
    type Item = Declaration<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.text.as_bytes();
        while self.position < bytes.len() {
            let start = self.position;
            let mut i = start;
            let mut quote = 0;
            let mut depth = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if quote != 0 {
                    if c == b'\\' {
                        i += 2;
                        continue;
                    }
                    if c == quote {
                        quote = 0;
                    }
                } else {
                    match c {
                        b'\'' | b'"' => quote = c,
                        b'(' => depth += 1,
                        b')' => depth = depth.saturating_sub(1),
                        b';' if depth == 0 => break,
                        _ => {}
                    }
                }
                i += 1;
            }
            self.position = i.saturating_add(1);
            // An unterminated quote prevents the old JS scanner's EOF split.
            if quote != 0 {
                return None;
            }
            let part = &self.text[start..i.min(bytes.len())];
            let Some((key, value)) = part.split_once(':') else {
                continue;
            };
            let key = name(trim(key), false);
            let mut value = trim(value);
            let mut important = false;
            if let Some(suffix) = value.get(value.len().saturating_sub(9)..)
                && suffix.eq_ignore_ascii_case("important")
            {
                let prefix = value[..value.len() - 9].trim_end_matches(whitespace);
                if let Some(prefix) = prefix.strip_suffix('!') {
                    value = trim(prefix);
                    important = true;
                }
            }
            if !key.is_empty() && !value.is_empty() {
                return Some(Declaration {
                    name: key,
                    value,
                    important,
                });
            }
        }
        None
    }
}

pub(crate) fn find<'a>(text: &'a str, name: &str) -> Option<Declaration<'a>> {
    declarations(text).filter(|d| d.name == name).last()
}

pub(crate) fn append(out: &mut String, name: &str, value: &str, important: bool) {
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(name);
    out.push_str(": ");
    out.push_str(value);
    if important {
        out.push_str(" !important");
    }
    out.push(';');
}

pub(crate) fn serialize(text: &str, omit: Option<&str>, extra: usize) -> String {
    let mut out = String::with_capacity(text.len() + extra);
    for d in declarations(text) {
        if omit != Some(d.name.as_ref()) {
            append(&mut out, &d.name, d.value, d.important);
        }
    }
    out
}
