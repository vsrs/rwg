//! `cargo run -p xtask -- check-samples [--strict]`: does the site's set of
//! samples (`site/samples/**/*.html`, the pages its pictures are drawn
//! from) use every feature rwg supports, one way or another?
//!
//! What rwg supports is read from its own sources, so the list can't go
//! stale: the CSS properties the declaration parser has an arm for (less
//! the ones it only stores, `docs/css/support.md` section 6), the pseudo-classes
//! the selector parser and the element states know, the pseudo-elements the
//! engine styles, the at-rules the sheet parser takes, the HTML elements
//! the parser knows (less the ones nothing renders), the `<input>` /
//! `<button>` types the UA sheet gives a control, and the script's
//! `Element` members and globals. What the samples use is read from their
//! text. Prints, per kind, what no sample uses yet; `--strict` fails on any.

use std::collections::BTreeSet;
use std::path::Path;

/// Properties the parser keeps as text without using them
/// (`docs/css/support.md` section 6).
const STORED_ONLY: &[&str] = &[
    "filter",
    "backdrop-filter",
    "clip-path",
    "mask",
    "object-fit",
    "aspect-ratio",
    "user-select",
    "will-change",
];

/// Known elements a sample can't show: the document's own, media and
/// embeds, templates, and the parts of other elements.
const NOT_SHOWN: &[&str] = &[
    "html", "head", "body", "base", "link", "meta", "title", "style", "script", "noscript", "area",
    "map", "audio", "video", "canvas", "embed", "iframe", "object", "param", "picture", "source",
    "track", "template", "slot", "datalist", "ruby", "rp", "rt", "col", "colgroup", "option",
    "optgroup", // Native table layout requires the optional table feature.
    "table", "caption", "thead", "tbody", "tfoot", "tr", "td", "th",
];

/// Pseudo-classes that are another's alias, or that the engine sets for
/// itself.
const NOT_AUTHORED: &[&str] = &["readonly", "matches", "rwg-modal", "window"];

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// The string literals in `text`.
fn literals(text: &str) -> Vec<&str> {
    text.split('"').skip(1).step_by(2).collect()
}

/// The lines of `src` from the one starting with `start` to the next line
/// that is exactly `end`.
fn section<'a>(src: &'a str, start: &str, end: &str) -> Vec<&'a str> {
    let mut lines = src.lines().skip_while(|l| !l.starts_with(start));
    let first = lines.next().into_iter();
    first.chain(lines.take_while(|l| *l != end)).collect()
}

/// An identifier (letters, digits, `-`, `_`) at the start of `s`.
fn ident(s: &str) -> &str {
    let n = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .unwrap_or(s.len());
    &s[..n]
}

/// The `match` arm patterns of `parse_declaration_now`, one per line or
/// several on one: `"color" => ...`, `"a" | "b" => ...`, `| "c"`.
fn properties(root: &Path) -> BTreeSet<String> {
    let src = read(root, "crates/rwg-css/src/properties/parse.rs");
    let mut out = BTreeSet::new();
    for l in section(&src, "fn parse_declaration_now(", "}") {
        let t = l.trim_start();
        if l.len() - t.len() == 8 && (t.starts_with('"') || t.starts_with("| \"")) {
            let pats = t.split_once("=>").map_or(t, |(p, _)| p);
            out.extend(literals(pats).into_iter().map(str::to_owned));
        }
    }
    out.retain(|p| !STORED_ONLY.contains(&p.as_str()));
    out
}

fn pseudo_classes(root: &Path) -> BTreeSet<String> {
    let sel = read(root, "crates/rwg-css/src/selector.rs");
    let mut out = BTreeSet::new();
    for l in section(&sel, "    fn parse_pseudo_class(", "    }") {
        if let Some((pats, _)) = l.split_once("=>")
            && l.contains("PseudoClass::")
        {
            out.extend(literals(pats).into_iter().map(str::to_owned));
        }
    }
    // the element states: `Hover = "hover",`
    for l in read(root, "crates/rwg-css/src/state.rs").lines() {
        if let Some((name, rest)) = l.trim().split_once(" = \"")
            && name.starts_with(|c: char| c.is_ascii_uppercase())
            && name.chars().all(|c| c.is_ascii_alphanumeric())
            && let Some(lit) = rest.strip_suffix("\",")
        {
            out.insert(lit.to_owned());
        }
    }
    out.retain(|p| !NOT_AUTHORED.contains(&p.as_str()));
    out
}

/// The pseudo-elements the engine asks the stylist about.
fn pseudo_elements(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for rel in [
        "crates/rwg-engine/src/style.rs",
        "crates/rwg-engine/src/behavior/edit.rs",
    ] {
        let src = read(root, rel);
        for call in ["uses_pseudo(\"", "pseudo_style(\""] {
            for (i, _) in src.match_indices(call) {
                out.insert(ident(&src[i + call.len()..]).to_owned());
            }
        }
    }
    out
}

/// The at-rules the sheet parser takes (`@import` aside: a sample is one
/// file), and `@keyframes`, which the cascade collects.
fn at_rules(root: &Path) -> BTreeSet<String> {
    let src = read(root, "crates/rwg-css/src/parser.rs");
    let call = "name.eq_ignore_ascii_case(\"";
    let mut out: BTreeSet<String> = src
        .match_indices(call)
        .map(|(i, _)| ident(&src[i + call.len()..]).to_owned())
        .collect();
    out.remove("import");
    out.insert("keyframes".to_owned());
    out
}

fn elements(root: &Path) -> BTreeSet<String> {
    let html = read(root, "crates/rwg-dom/src/html.rs");
    let mut out = BTreeSet::new();
    for l in section(&html, "const KNOWN_HTML_ELEMENTS", "];")
        .iter()
        .skip(1)
    {
        out.extend(literals(l).into_iter().map(str::to_owned));
    }
    out.retain(|e| !NOT_SHOWN.contains(&e.as_str()));
    out
}

/// `input[type=x]` / `button[type=x]` the UA sheet styles or attaches a
/// behavior to.
fn control_types(root: &Path) -> BTreeSet<String> {
    let ua = read(root, "crates/rwg-css/src/ua.rs");
    let mut out = BTreeSet::new();
    for tag in ["input", "button"] {
        let pat = format!("{tag}[type=");
        for (i, _) in ua.match_indices(&pat) {
            out.insert(format!("{tag} type={}", ident(&ua[i + pat.len()..])));
        }
    }
    out
}

/// The script's `Element` members (`el.x`) and its globals (`window.x =`,
/// `globalThis.x =`).
fn script_api(root: &Path) -> BTreeSet<String> {
    let prelude = read(root, "crates/rwg-script/src/prelude.js");
    let mut out = BTreeSet::new();
    for l in section(&prelude, "class Element {", "}") {
        let t = l.trim_start();
        if l.len() - t.len() != 2 {
            continue;
        }
        let t = ["get ", "set ", "static "]
            .iter()
            .fold(t, |t, p| t.strip_prefix(p).unwrap_or(t));
        let name = ident(t);
        if !name.is_empty()
            && t[name.len()..].starts_with('(')
            && !name.starts_with('_')
            && name != "constructor"
        {
            out.insert(format!("el.{name}"));
        }
    }
    for l in prelude.lines() {
        for prefix in ["globalThis.", "window."] {
            if let Some(rest) = l.strip_prefix(prefix) {
                let name = ident(rest);
                if !name.is_empty()
                    && !name.starts_with("__")
                    && rest[name.len()..].trim_start().starts_with('=')
                {
                    out.insert(name.to_owned());
                }
            }
        }
    }
    out
}

/// Every sample's text.
fn samples(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for g in std::fs::read_dir(root.join("site/samples"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for f in std::fs::read_dir(g.path()).into_iter().flatten().flatten() {
            if f.path().extension().is_some_and(|e| e == "html") {
                out.push(std::fs::read_to_string(f.path()).unwrap_or_default());
            }
        }
    }
    out
}

/// The text between each `open` and the next `close`.
fn blocks<'a>(src: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(a) = rest.find(open) {
        let body = &rest[a + open.len()..];
        let Some(b) = body.find(close) else { break };
        out.push(&body[..b]);
        rest = &body[b..];
    }
    out
}

/// The identifiers right after each `prefix` in `text`, lowercased.
fn idents_after(text: &str, prefix: &str) -> BTreeSet<String> {
    text.match_indices(prefix)
        .map(|(i, _)| ident(&text[i + prefix.len()..]).to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The identifiers right before each `:` in `css` (property names, and
/// some selector words, which no property is named like).
fn property_names(css: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (i, _) in css.match_indices(':') {
        let head = css[..i].trim_end();
        let start = head
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .map_or(0, |j| j + 1);
        if start < head.len() {
            out.insert(head[start..].to_ascii_lowercase());
        }
    }
    out
}

struct Kind {
    name: &'static str,
    supported: BTreeSet<String>,
    used: BTreeSet<String>,
}

pub fn run(root: &Path, strict: bool) -> i32 {
    let pages = samples(root);
    let mut css = String::new();
    let mut script = String::new();
    let mut controls = BTreeSet::new();
    for p in &pages {
        for b in blocks(p, "<style>", "</style>") {
            css.push_str(b);
            css.push('\n');
        }
        for b in blocks(p, "style=\"", "\"") {
            css.push_str(b);
            css.push_str(";\n");
        }
        for b in blocks(p, "<script", "</script>") {
            script.push_str(b);
            script.push('\n');
        }
        for tag in ["input", "button"] {
            for b in blocks(p, &format!("<{tag} "), ">") {
                if let Some(t) = idents_after(b, "type=\"").into_iter().next() {
                    controls.insert(format!("{tag} type={t}"));
                }
            }
        }
    }
    let all = pages.join("\n");
    let api = script_api(root);
    // `.name` / `name` as a whole word in a script
    let script_uses = |name: &str, dot: bool| {
        let pat = if dot {
            format!(".{name}")
        } else {
            name.to_owned()
        };
        script.match_indices(&pat).any(|(i, _)| {
            let before = script[..i].chars().next_back();
            let after = script[i + pat.len()..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            !word(after) && (dot || !word(before) && before != Some('.'))
        })
    };
    let script_used = api
        .iter()
        .filter(|a| match a.strip_prefix("el.") {
            Some(m) => script_uses(m, true),
            None => script_uses(a, false),
        })
        .cloned()
        .collect();
    let kinds = [
        Kind {
            name: "CSS properties",
            supported: properties(root),
            used: property_names(&css),
        },
        Kind {
            name: "pseudo-classes",
            supported: pseudo_classes(root),
            used: idents_after(&css.replace("::", " "), ":"),
        },
        Kind {
            name: "pseudo-elements",
            supported: pseudo_elements(root),
            used: idents_after(&css, "::"),
        },
        Kind {
            name: "at-rules",
            supported: at_rules(root),
            used: idents_after(&css, "@"),
        },
        Kind {
            name: "HTML elements",
            supported: elements(root),
            used: idents_after(&all, "<"),
        },
        Kind {
            name: "control types",
            supported: control_types(root),
            used: controls,
        },
        Kind {
            name: "script API",
            supported: api,
            used: script_used,
        },
    ];

    let mut missing_total = 0;
    println!("{} samples", pages.len());
    for k in &kinds {
        let missing: Vec<&str> = k
            .supported
            .iter()
            .filter(|s| !k.used.contains(*s))
            .map(String::as_str)
            .collect();
        missing_total += missing.len();
        let used = k.supported.len() - missing.len();
        println!("{:16} {used:>3} / {:<3}", k.name, k.supported.len());
        if !missing.is_empty() {
            println!("    not yet: {}", missing.join(", "));
        }
    }
    i32::from(strict && missing_total > 0)
}
