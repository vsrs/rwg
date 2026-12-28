use rwg_js_compiler::{Compiler, DebugInfo, Mode};
use std::{env, fs, path::PathBuf};

fn main() {
    let info = if cfg!(feature = "script-js-debug-none") {
        DebugInfo::None
    } else {
        DebugInfo::Lines
    };
    let compiler = Compiler::new()
        .expect("create builtin JS compiler")
        .debug_info(info);
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut files = vec!["prelude.js", "kbd.js"];
    if env::var_os("CARGO_FEATURE_SYSTEM_DRAG_DROP").is_some()
        && matches!(
            env::var("CARGO_CFG_TARGET_OS").as_deref(),
            Ok("windows" | "macos" | "linux")
        )
    {
        files.push("drag_source.js");
    }
    if env::var_os("CARGO_FEATURE_SYSTEM_DIALOGS").is_some() {
        files.push("system_dialogs.js");
    }
    if env::var_os("CARGO_FEATURE_TABLE").is_some() {
        files.push("table.js");
    }
    if env::var_os("CARGO_FEATURE_VTREE").is_some() {
        files.push("vtree.js");
    }
    for file in files {
        let path = format!("src/{file}");
        println!("cargo::rerun-if-changed={path}");
        let source = fs::read_to_string(&path).expect("read builtin source");
        let source = select_features(&source);
        let filtered = output.join(file);
        if fs::read_to_string(&filtered).ok().as_deref() != Some(source.as_str()) {
            fs::write(filtered, &source).expect("write builtin source");
        }
        // Preserve the strict eval policy previously used for every builtin.
        let source = format!("\"use strict\";{source}");
        let bytes = compiler
            .compile(file, &source, Mode::Script)
            .unwrap_or_else(|e| panic!("{e}"));
        let path = output.join(format!("{file}.qbc"));
        if fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            fs::write(path, bytes).expect("write builtin bytecode");
        }
    }
}

// Small, deliberately non-nesting source sections. Validate every marker so
// an accidental typo cannot silently erase part of a builtin.
fn select_features(source: &str) -> String {
    let mut section = None;
    let mut output = String::with_capacity(source.len());
    for line in source.lines() {
        match line.trim() {
            "// #if textarea" => {
                assert!(section.is_none(), "nested builtin feature section");
                section = Some(env::var_os("CARGO_FEATURE_TEXTAREA").is_some());
            }
            "// #endif" => {
                assert!(section.take().is_some(), "unmatched builtin feature end");
            }
            marker if marker.starts_with("// #if") => panic!("unknown builtin feature: {marker}"),
            _ if section != Some(false) => {
                output.push_str(line);
                output.push('\n');
            }
            _ => {}
        }
    }
    assert!(section.is_none(), "unclosed builtin feature section");
    output
}
