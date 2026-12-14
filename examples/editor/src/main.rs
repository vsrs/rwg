//! `<textarea>` as an editor (ADR-0141): a code pane highlighted from Rust
//! (keywords, strings, numbers, `/* ... */` comments across lines, a colour
//! swatch before every `#rrggbb`) with line numbers, and a Markdown pane
//! highlighted from script (heading lines, `**bold**`, `` `code` ``,
//! fenced blocks). The buttons set marks from script: "Check" underlines
//! every `TODO` with a tip, "Fold" folds the first `{ ... }` block, "Chip"
//! puts a JSX element in the Markdown text at the caret.
//!
//!   cargo run -p rwg-example-editor --bin editor

use rwg::highlight::{Highlighter, HlRun, LineStyle, Widget};

const PAGE: &str = include_str!("page.html");

/// A small Rust-ish highlighter; its state: inside a block comment.
struct Code;

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "pub", "struct", "impl", "for", "in", "if", "else", "match", "return",
    "use", "const", "while", "loop", "self", "Self",
];

impl Highlighter for Code {
    type State = bool;

    fn start(&self) -> bool {
        false
    }

    fn line(&self, text: &str, inside: &bool, out: &mut LineStyle) -> bool {
        let b = text.as_bytes();
        let mut i = 0;
        let mut inside = *inside;
        while i < b.len() {
            if inside {
                let end = text[i..].find("*/").map_or(b.len(), |e| i + e + 2);
                out.runs.push(HlRun::new(i..end, "comment"));
                inside = end == b.len() && !text[i..].contains("*/");
                i = end;
                continue;
            }
            let c = b[i];
            if text[i..].starts_with("//") {
                out.runs.push(HlRun::new(i..b.len(), "comment"));
                break;
            } else if text[i..].starts_with("/*") {
                inside = true;
            } else if c == b'"' {
                let end = text[i + 1..].find('"').map_or(b.len(), |e| i + e + 2);
                out.runs.push(HlRun::new(i..end, "string"));
                // a colour literal gets a swatch in front of it
                if text[i + 1..end.saturating_sub(1).max(i + 1)].starts_with('#') {
                    out.widgets
                        .push((i + 1..i + 1, Widget::class("swatch").tip("a colour")));
                }
                i = end;
            } else if c.is_ascii_digit() {
                let end = i + text[i..]
                    .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '.' && ch != '_')
                    .unwrap_or(b.len() - i);
                out.runs.push(HlRun::new(i..end, "number"));
                i = end;
            } else if c.is_ascii_alphabetic() || c == b'_' {
                let end = i + text[i..]
                    .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
                    .unwrap_or(b.len() - i);
                let word = &text[i..end];
                if KEYWORDS.contains(&word) {
                    out.runs.push(HlRun::new(i..end, "keyword"));
                } else if word.starts_with(char::is_uppercase) {
                    out.runs.push(HlRun::new(i..end, "type"));
                }
                i = end;
            } else {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        inside
    }
}

fn main() {
    rwg::Window::builder()
        .size(1100.0, 700.0)
        .html(PAGE)
        .on_ready(|_, doc| {
            let code = doc.query("#code").expect("#code");
            doc.set_highlighter(code, Code);
            doc.set_focus(Some(code), false);
        })
        .open();
    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}
