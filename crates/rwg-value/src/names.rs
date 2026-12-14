//! Shared identifier conversions. CSS, dataset and component tags have
//! deliberately different policies; ASCII case boundaries stay ASCII.

use std::borrow::Cow;

pub mod ident;

fn hyphenate(name: &str, leading: bool) -> Cow<'_, str> {
    if !name.bytes().any(|c| c.is_ascii_uppercase()) {
        return Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len() + 8);
    push_hyphenated(&mut out, name, leading);
    Cow::Owned(out)
}

fn push_hyphenated(out: &mut String, name: &str, leading: bool) {
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if leading || i != 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
}

/// A keyword/enum name: `InlineBlock` -> `inline-block`, `URL` -> `u-r-l`.
pub fn kebab_case(name: &str) -> Cow<'_, str> {
    hyphenate(name, false)
}

/// CSSOM property spelling, including `cssFloat` and case-sensitive custom
/// properties. An initial capital retains its leading hyphen (`WebkitX`).
pub fn css_property_name(name: &str) -> Cow<'_, str> {
    if name.starts_with("--") {
        Cow::Borrowed(name)
    } else if name == "cssFloat" {
        Cow::Borrowed("float")
    } else {
        hyphenate(name, true)
    }
}

/// Dataset property -> attribute: `rowId` -> `data-row-id`.
pub fn data_attribute_name(name: &str) -> String {
    let caps = name.bytes().filter(u8::is_ascii_uppercase).count();
    let mut out = String::with_capacity(5 + name.len() + caps);
    out.push_str("data-");
    push_hyphenated(&mut out, name, true);
    out
}

/// Dataset attribute -> property; only `-` followed by ASCII a-z is folded.
pub fn data_property_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name
        .strip_prefix("data-")
        .unwrap_or(name)
        .chars()
        .peekable();
    while let Some(c) = chars.next() {
        if c == '-' && chars.peek().is_some_and(char::is_ascii_lowercase) {
            out.push(chars.next().unwrap().to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// JSX host label. Acronym runs stay together; invalid UTF-16 code units
/// become hyphens, matching the original non-Unicode JS regexp.
pub fn component_tag(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut previous = None::<char>;
    for c in name.chars() {
        if c.is_ascii_uppercase()
            && previous.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
        {
            out.push('-');
        }
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
            out.push(c.to_ascii_lowercase());
        } else {
            for _ in 0..c.len_utf16() {
                out.push('-');
            }
        }
        previous = Some(c);
    }
    out
}

/// Markup tag lookup: capitalize each nonempty hyphen/underscore-delimited
/// piece, preserving the remainder and Unicode uppercase expansion.
pub fn pascal_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for part in name.split(['-', '_']).filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversions_keep_their_distinct_boundary_rules() {
        for (name, css, keyword, tag) in [
            ("HTMLInput", "-h-t-m-l-input", "h-t-m-l-input", "htmlinput"),
            ("cssFloat", "float", "css-float", "css-float"),
            ("UserCard", "-user-card", "user-card", "user-card"),
            ("x2D", "x2-d", "x2-d", "x2-d"),
            ("--MyColor", "--MyColor", "---my-color", "--my-color"),
            ("", "", "", ""),
        ] {
            assert_eq!(css_property_name(name), css);
            assert_eq!(kebab_case(name), keyword);
            assert_eq!(component_tag(name), tag);
        }
        assert!(matches!(css_property_name("font-size"), Cow::Borrowed(_)));
        assert_eq!(data_attribute_name("cssFloat"), "data-css-float");
        assert_eq!(data_attribute_name("rowId"), "data-row-id");
        assert_eq!(data_property_name("data-row-id"), "rowId");
        assert_eq!(data_property_name("data-a-1-B"), "a-1-B");
        assert_eq!(component_tag("x\u{1f680}Y"), "x--y");
        assert_eq!(css_property_name("\u{e9}X"), "\u{e9}-x");
        assert_eq!(pascal_case("--user_card"), "UserCard");
        assert_eq!(pascal_case("\u{df}-x"), "SSX");
    }
}
