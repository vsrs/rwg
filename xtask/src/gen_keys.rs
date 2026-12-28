//! `gen-keys` (ADR-0190): the keyboard key tables, from one source.
//!
//! `crates/rwg-engine/keys.txt` lists the W3C UI Events named `key` values
//! with the Windows virtual keys that give them, and the `code` values with
//! their location and platform key codes. From it:
//!
//! - `crates/rwg-engine/src/keys_gen.rs`: `NamedKey`, `Code`;
//! - `crates/rwg-win/src/keyboard_gen.rs`: virtual key / scan code -> those;
//! - `crates/rwg-linux/src/keyboard_gen.rs`: evdev code -> `Code`;
//! - `crates/rwg-mac/src/keyboard_gen.rs`: macOS key code (`mac=`) -> those
//!   (ADR-0243);
//! - `crates/rwg-script/src/kbd.js`: `kbd.Key`, `kbd.Code`, `kbd.KeyCode`,
//!   `kbd.Location`.
//!
//! `--check` only compares: non-zero when a file is out of date.

use std::fmt::Write as _;
use std::path::Path;

const TABLE: &str = "crates/rwg-engine/keys.txt";
const ENGINE: &str = "crates/rwg-engine/src/keys_gen.rs";
const WIN: &str = "crates/rwg-win/src/keyboard_gen.rs";
const LINUX: &str = "crates/rwg-linux/src/keyboard_gen.rs";
const MAC: &str = "crates/rwg-mac/src/keyboard_gen.rs";
const JS: &str = "crates/rwg-script/src/kbd.js";

/// A named `key` value and the virtual keys that give it.
struct NamedRow {
    name: String,
    vks: Vec<u32>,
    /// the macOS key codes that give it
    macs: Vec<u32>,
}

/// A `code` value: its location, its `keyCode` (the USB HID usage) and the
/// scan codes that give it.
struct CodeRow {
    name: String,
    location: &'static str,
    usb: u32,
    scans: Vec<u32>,
    evdev: Vec<u32>,
    /// the macOS key codes that give it
    macs: Vec<u32>,
}

struct Table {
    keys: Vec<NamedRow>,
    codes: Vec<CodeRow>,
}

fn number(s: &str, line: usize) -> Result<u32, String> {
    let hex = s
        .strip_prefix("0x")
        .ok_or_else(|| format!("{TABLE}:{line}: `{s}` isn't 0x..."))?;
    u32::from_str_radix(hex, 16).map_err(|e| format!("{TABLE}:{line}: `{s}`: {e}"))
}

/// A row's numbers, split: the Windows ones, and the `mac=` ones.
fn numbers<'a>(
    words: impl Iterator<Item = &'a str>,
    line: usize,
) -> Result<(Vec<u32>, Vec<u32>), String> {
    let (mut win, mut mac) = (Vec::new(), Vec::new());
    for w in words {
        match w.strip_prefix("mac=") {
            Some(m) => mac.push(number(m, line)?),
            None => win.push(number(w, line)?),
        }
    }
    Ok((win, mac))
}

fn ident(s: &str, line: usize) -> Result<String, String> {
    let ok = s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && s.chars().all(|c| c.is_ascii_alphanumeric());
    if ok {
        Ok(s.to_string())
    } else {
        Err(format!("{TABLE}:{line}: `{s}` isn't a key name"))
    }
}

fn parse(text: &str) -> Result<Table, String> {
    let mut t = Table {
        keys: Vec::new(),
        codes: Vec::new(),
    };
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let content = raw.split('#').next().unwrap_or("").trim();
        if content.is_empty() {
            continue;
        }
        let mut words = content.split_whitespace();
        match words.next() {
            Some("key") => {
                let name = ident(words.next().unwrap_or(""), line)?;
                let (vks, macs) = numbers(words, line)?;
                t.keys.push(NamedRow { name, vks, macs });
            }
            Some("code") => {
                let name = ident(words.next().unwrap_or(""), line)?;
                let location = match words.next() {
                    Some("standard") => "Standard",
                    Some("left") => "Left",
                    Some("right") => "Right",
                    Some("numpad") => "Numpad",
                    other => return Err(format!("{TABLE}:{line}: location {other:?}")),
                };
                let usb = number(words.next().unwrap_or(""), line)?;
                let evdev = words
                    .clone()
                    .filter_map(|s| s.strip_prefix("evdev="))
                    .map(|s| number(s, line))
                    .collect::<Result<Vec<_>, _>>()?;
                let (scans, macs) = numbers(words.filter(|s| !s.starts_with("evdev=")), line)?;
                t.codes.push(CodeRow {
                    name,
                    location,
                    usb,
                    scans,
                    evdev,
                    macs,
                });
            }
            other => return Err(format!("{TABLE}:{line}: {other:?} isn't `key` / `code`")),
        }
    }
    // one name once; one virtual key / scan code for one value
    let mut seen = std::collections::HashSet::new();
    for n in t
        .keys
        .iter()
        .map(|k| ("key", &k.name))
        .chain(t.codes.iter().map(|c| ("code", &c.name)))
    {
        if !seen.insert(n) {
            return Err(format!("{TABLE}: {} `{}` twice", n.0, n.1));
        }
    }
    let mut vks = std::collections::HashSet::new();
    for k in &t.keys {
        for &v in &k.vks {
            if !vks.insert(v) {
                return Err(format!("{TABLE}: virtual key {v:#04x} twice"));
            }
        }
    }
    let mut evdev = std::collections::HashSet::new();
    let mut scans = std::collections::HashSet::new();
    for c in &t.codes {
        for &s in &c.evdev {
            if !evdev.insert(s) {
                return Err(format!("{TABLE}: evdev code {s:#04x} twice"));
            }
        }
        for &s in &c.scans {
            if !scans.insert(s) {
                return Err(format!("{TABLE}: scan code {s:#05x} twice"));
            }
        }
    }
    // a macOS key code: one named key, one code
    for (what, macs) in [
        (
            "key",
            t.keys.iter().flat_map(|k| &k.macs).collect::<Vec<_>>(),
        ),
        ("code", t.codes.iter().flat_map(|c| &c.macs).collect()),
    ] {
        let mut seen = std::collections::HashSet::new();
        for &m in macs {
            if !seen.insert(m) {
                return Err(format!("{TABLE}: {what} mac={m:#04x} twice"));
            }
        }
    }
    // one `keyCode` for one code, 0 only for `Unidentified`
    let mut usbs = std::collections::HashSet::new();
    for c in &t.codes {
        if (c.usb == 0) != (c.name == "Unidentified") {
            return Err(format!("{TABLE}: code `{}` usb {:#08x}", c.name, c.usb));
        }
        if !usbs.insert(c.usb) {
            return Err(format!("{TABLE}: usb {:#08x} twice", c.usb));
        }
    }
    for must in ["Unidentified", "Dead"] {
        if !t.keys.iter().any(|k| k.name == must) {
            return Err(format!("{TABLE}: key `{must}` is required"));
        }
    }
    if !t.codes.iter().any(|c| c.name == "Unidentified") {
        return Err(format!("{TABLE}: code `Unidentified` is required"));
    }
    Ok(t)
}

const HEADER: &str = "@generated by `cargo run -p xtask -- gen-keys` from \
                      `crates/rwg-engine/keys.txt` (ADR-0190); edit the table, not this file.";

/// `name` and its W3C string, as an enum with `as_str` / `parse` / `ALL`.
fn string_enum(out: &mut String, ty: &str, doc: &str, names: &[&str]) {
    let _ = writeln!(out, "{doc}");
    let _ = writeln!(out, "#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]");
    let _ = writeln!(out, "pub enum {ty} {{");
    for n in names {
        let _ = writeln!(out, "    {n},");
    }
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "impl {ty} {{");
    let _ = writeln!(out, "    /// Every value, in the table's order.");
    let _ = writeln!(out, "    pub const ALL: &'static [{ty}] = &[");
    for n in names {
        let _ = writeln!(out, "        {ty}::{n},");
    }
    let _ = writeln!(out, "    ];\n");
    let _ = writeln!(out, "    /// The W3C string.");
    let _ = writeln!(out, "    pub const fn as_str(self) -> &'static str {{");
    let _ = writeln!(out, "        match self {{");
    for n in names {
        let _ = writeln!(out, "            {ty}::{n} => \"{n}\",");
    }
    let _ = writeln!(out, "        }}\n    }}\n");
    let _ = writeln!(out, "    /// The value with W3C string `s`.");
    let _ = writeln!(out, "    pub fn parse(s: &str) -> Option<{ty}> {{");
    let _ = writeln!(out, "        Some(match s {{");
    for n in names {
        let _ = writeln!(out, "            \"{n}\" => {ty}::{n},");
    }
    let _ = writeln!(out, "            _ => return None,");
    let _ = writeln!(out, "        }})\n    }}\n}}\n");
}

fn engine_rs(t: &Table) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// {HEADER}\n");
    let _ = writeln!(out, "use super::Location;\n");
    let keys: Vec<&str> = t.keys.iter().map(|k| k.name.as_str()).collect();
    let codes: Vec<&str> = t.codes.iter().map(|c| c.name.as_str()).collect();
    string_enum(
        &mut out,
        "NamedKey",
        "/// A `KeyboardEvent.key` value that names a key rather than the text it\n\
         /// types (W3C UI Events); [`super::Key::Named`].",
        &keys,
    );
    string_enum(
        &mut out,
        "Code",
        "/// A `KeyboardEvent.code` value: the physical key, whatever the layout\n\
         /// (W3C UI Events).",
        &codes,
    );
    let _ = writeln!(out, "impl Code {{");
    let _ = writeln!(
        out,
        "    /// Where the key is: one of a left / right pair, on the numeric"
    );
    let _ = writeln!(out, "    /// keypad, or neither.");
    let _ = writeln!(out, "    pub const fn location(self) -> Location {{");
    let _ = writeln!(out, "        match self {{");
    for loc in ["Left", "Right", "Numpad"] {
        let of: Vec<String> = t
            .codes
            .iter()
            .filter(|c| c.location == loc)
            .map(|c| format!("Code::{}", c.name))
            .collect();
        if !of.is_empty() {
            let _ = writeln!(out, "            {} => Location::{loc},", of.join(" | "));
        }
    }
    let _ = writeln!(out, "            _ => Location::Standard,");
    let _ = writeln!(out, "        }}\n    }}\n");
    let _ = writeln!(out, "    /// The digit of a `Digit0`...`Digit9` key.");
    let _ = writeln!(out, "    pub const fn digit(self) -> Option<u8> {{");
    let _ = writeln!(out, "        match self {{");
    for d in 0..10 {
        let _ = writeln!(out, "            Code::Digit{d} => Some({d}),");
    }
    let _ = writeln!(out, "            _ => None,");
    let _ = writeln!(out, "        }}\n    }}\n");
    let _ = writeln!(
        out,
        "    /// The letter of a `KeyA`...`KeyZ` key, lowercase."
    );
    let _ = writeln!(out, "    pub const fn letter(self) -> Option<char> {{");
    let _ = writeln!(out, "        match self {{");
    for c in 'a'..='z' {
        let _ = writeln!(
            out,
            "            Code::Key{} => Some('{c}'),",
            c.to_ascii_uppercase()
        );
    }
    let _ = writeln!(out, "            _ => None,");
    let _ = writeln!(out, "        }}\n    }}\n");
    let _ = writeln!(
        out,
        "    /// `KeyboardEvent.keyCode`: this key as a number, `kbd.KeyCode` in a"
    );
    let _ = writeln!(
        out,
        "    /// script: the key's USB HID usage, page << 16 | usage; 0 for"
    );
    let _ = writeln!(out, "    /// `Unidentified` (ADR-0232).");
    let _ = writeln!(out, "    pub const fn key_code(self) -> u32 {{");
    let _ = writeln!(out, "        match self {{");
    for c in &t.codes {
        let _ = writeln!(out, "            Code::{} => {:#08x},", c.name, c.usb);
    }
    let _ = writeln!(out, "        }}\n    }}\n}}");
    out
}

fn win_rs(t: &Table) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// {HEADER}\n");
    let _ = writeln!(out, "use rwg_engine::{{Code, NamedKey}};\n");
    let mut vks: Vec<(u32, &str)> = t
        .keys
        .iter()
        .flat_map(|k| k.vks.iter().map(move |&v| (v, k.name.as_str())))
        .collect();
    vks.sort();
    let _ = writeln!(
        out,
        "/// The named `key` a virtual key gives; `None`: the layout decides"
    );
    let _ = writeln!(out, "/// (a text key).");
    let _ = writeln!(
        out,
        "pub(crate) fn named_key(vk: u16) -> Option<NamedKey> {{"
    );
    let _ = writeln!(out, "    Some(match vk {{");
    for (v, n) in vks {
        let _ = writeln!(out, "        {v:#04X} => NamedKey::{n},");
    }
    let _ = writeln!(out, "        _ => return None,");
    let _ = writeln!(out, "    }})\n}}\n");
    code_match(
        &mut out,
        t,
        |c| &c.scans,
        "/// The `code` of a scan code (the extended bit folded in as `0x1xx`).",
        "scan_to_code",
        5,
    );
    out
}

fn linux_rs(t: &Table) -> String {
    let mut out = format!("// {HEADER}\n\nuse rwg_engine::Code;\n\n");
    code_match(
        &mut out,
        t,
        |c| &c.evdev,
        "/// Physical Linux input code, before XKB adds its offset.",
        "evdev_to_code",
        4,
    );
    out
}

fn code_match(
    out: &mut String,
    t: &Table,
    field: fn(&CodeRow) -> &[u32],
    doc: &str,
    name: &str,
    width: usize,
) {
    let mut scans: Vec<(u32, &str)> = t
        .codes
        .iter()
        .flat_map(|c| field(c).iter().map(move |&s| (s, c.name.as_str())))
        .collect();
    scans.sort();
    let _ = writeln!(out, "{doc}");
    let _ = writeln!(out, "pub(crate) fn {name}(scan: u32) -> Code {{");
    let _ = writeln!(out, "    match scan {{");
    for (s, n) in scans {
        let _ = writeln!(out, "        {s:#0width$X} => Code::{n},");
    }
    let _ = writeln!(out, "        _ => Code::Unidentified,");
    let _ = writeln!(out, "    }}\n}}");
}

fn mac_rs(t: &Table) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// {HEADER}\n");
    let _ = writeln!(out, "use rwg_engine::{{Code, NamedKey}};\n");
    let mut keys: Vec<(u32, &str)> = t
        .keys
        .iter()
        .flat_map(|k| k.macs.iter().map(move |&v| (v, k.name.as_str())))
        .collect();
    keys.sort();
    let _ = writeln!(
        out,
        "/// The named `key` a macOS key code gives; `None`: the layout decides"
    );
    let _ = writeln!(out, "/// (a text key).");
    let _ = writeln!(
        out,
        "pub(crate) fn named_key(key_code: u16) -> Option<NamedKey> {{"
    );
    let _ = writeln!(out, "    Some(match key_code {{");
    for (v, n) in keys {
        let _ = writeln!(out, "        {v:#04X} => NamedKey::{n},");
    }
    let _ = writeln!(out, "        _ => return None,");
    let _ = writeln!(out, "    }})\n}}\n");
    let mut codes: Vec<(u32, &str)> = t
        .codes
        .iter()
        .flat_map(|c| c.macs.iter().map(move |&m| (m, c.name.as_str())))
        .collect();
    codes.sort();
    let _ = writeln!(
        out,
        "/// The `code` of a macOS key code (`NSEvent.keyCode`)."
    );
    let _ = writeln!(
        out,
        "pub(crate) fn key_code_to_code(key_code: u16) -> Code {{"
    );
    let _ = writeln!(out, "    match key_code {{");
    for (m, n) in codes {
        let _ = writeln!(out, "        {m:#04X} => Code::{n},");
    }
    let _ = writeln!(out, "        _ => Code::Unidentified,");
    let _ = writeln!(out, "    }}\n}}");
    out
}

fn js(t: &Table) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "// {HEADER}");
    let _ = writeln!(out, "//");
    let _ = writeln!(
        out,
        "// `kbd.Key.Enter === \"Enter\"`, `kbd.Code.KeyA === \"KeyA\"`,"
    );
    let _ = writeln!(
        out,
        "// `kbd.KeyCode.KeyA === 0x070004`, `kbd.Location.Numpad === 3`: compare"
    );
    let _ = writeln!(
        out,
        "// `e.key` / `e.code` / `e.keyCode` / `e.location` with them. A name"
    );
    let _ = writeln!(
        out,
        "// that isn't there throws, so a typo can't pass as `undefined`."
    );
    let _ = writeln!(out, "(() => {{");
    let _ = writeln!(
        out,
        "  const strict = (what, o) => new Proxy(Object.freeze(o), {{"
    );
    let _ = writeln!(out, "    get(t, p) {{");
    let _ = writeln!(
        out,
        "      if (typeof p !== \"string\" || p in t || p === \"toJSON\" || p === \"then\") return t[p];"
    );
    let _ = writeln!(
        out,
        "      throw new TypeError(what + \" has no '\" + p + \"'\");"
    );
    let _ = writeln!(out, "    }},");
    let _ = writeln!(out, "  }});");
    let _ = writeln!(
        out,
        "  const names = (list) => Object.fromEntries(list.map((n) => [n, n]));"
    );
    let list = |items: Vec<String>| {
        let mut s = String::new();
        let mut line = String::from("     ");
        for item in items {
            let item = format!(" {item},");
            if line.len() + item.len() > 78 {
                s.push_str(&line);
                s.push('\n');
                line = String::from("     ");
            }
            line.push_str(&item);
        }
        s.push_str(&line);
        s
    };
    let _ = writeln!(out, "  globalThis.kbd = Object.freeze({{");
    let _ = writeln!(out, "    Key: strict(\"kbd.Key\", names([");
    let _ = writeln!(
        out,
        "{}",
        list(t.keys.iter().map(|k| format!("\"{}\"", k.name)).collect())
    );
    let _ = writeln!(out, "    ])),");
    let _ = writeln!(out, "    Code: strict(\"kbd.Code\", names([");
    let _ = writeln!(
        out,
        "{}",
        list(t.codes.iter().map(|c| format!("\"{}\"", c.name)).collect())
    );
    let _ = writeln!(out, "    ])),");
    let _ = writeln!(out, "    KeyCode: strict(\"kbd.KeyCode\", {{");
    let _ = writeln!(
        out,
        "{}",
        list(
            t.codes
                .iter()
                .map(|c| format!("{}: {:#08x}", c.name, c.usb))
                .collect()
        )
    );
    let _ = writeln!(out, "    }}),");
    let _ = writeln!(
        out,
        "    Location: strict(\"kbd.Location\", {{ Standard: 0, Left: 1, Right: 2, Numpad: 3 }}),"
    );
    let _ = writeln!(out, "  }});");
    let _ = writeln!(out, "}})();");
    out
}

/// `src` through rustfmt, as `cargo fmt` would leave it.
fn rustfmt(root: &Path, src: &str) -> Result<String, String> {
    use std::io::Write as _;
    let mut child = std::process::Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout", "--quiet"])
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("rustfmt: {e}"))?;
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(src.as_bytes())
        .map_err(|e| format!("rustfmt: {e}"))?;
    let out = child
        .wait_with_output()
        .map_err(|e| format!("rustfmt: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rustfmt failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// The files from the table: `(path, contents)`.
pub fn generate(root: &Path) -> Result<Vec<(&'static str, String)>, String> {
    let text = std::fs::read_to_string(root.join(TABLE)).map_err(|e| format!("{TABLE}: {e}"))?;
    let t = parse(&text)?;
    Ok(vec![
        (ENGINE, rustfmt(root, &engine_rs(&t))?),
        (WIN, rustfmt(root, &win_rs(&t))?),
        (LINUX, rustfmt(root, &linux_rs(&t))?),
        (MAC, rustfmt(root, &mac_rs(&t))?),
        (JS, js(&t)),
    ])
}

/// Write the files, or with `check` only compare. The exit code.
pub fn run(root: &Path, check: bool) -> i32 {
    let files = match generate(root) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("gen-keys: {e}");
            return 1;
        }
    };
    let mut stale = 0;
    for (path, contents) in files {
        let full = root.join(path);
        let now = std::fs::read_to_string(&full)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        if now == contents {
            continue;
        }
        if check {
            eprintln!("gen-keys: {path} is out of date - run `cargo run -p xtask -- gen-keys`");
            stale += 1;
        } else if let Err(e) = std::fs::write(&full, contents) {
            eprintln!("gen-keys: {path}: {e}");
            return 1;
        } else {
            println!("gen-keys: wrote {path}");
        }
    }
    i32::from(stale > 0)
}

#[cfg(test)]
mod tests {
    /// The generated files match `keys.txt`: an edit to the table that
    /// wasn't regenerated fails here.
    #[test]
    fn generated_key_tables_are_current() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("the repo")
            .to_path_buf();
        assert_eq!(
            super::run(&root, true),
            0,
            "run `cargo run -p xtask -- gen-keys`"
        );
    }
}
