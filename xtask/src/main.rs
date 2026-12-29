//! Repo automation. Today: `bench` - run the perf benchmark, append the results
//! to this machine's `target/perf-history*.jsonl` (ADR-0240) with git metadata,
//! and print the delta vs the previous saved run.
//!
//!   cargo run -p xtask -- bench                 # run, save, compare vs last run
//!   cargo run -p xtask -- bench --no-save       # run + compare only
//!   cargo run -p xtask -- bench 5000            # extra node sizes forwarded
//!   cargo run -p xtask -- bench --check         # gate vs xtask/perf-budget.jsonl,
//!                                               # exit 1 on a budget breach (CI)
//!   cargo run -p xtask -- bench --update-budget # rewrite the budget from this run
//!
//! `perf-history.jsonl` is one JSON object per scenario per run:
//! `{ts, commit, dirty, nodes, scenario, restyle_ns, layout_ns, paint_ns,
//!   total_ns, allocs, bytes, resident_bytes?}`. Set RWG_BENCH_DIR to keep
//! the history outside the build directory.
//!
//! `perf-budget.jsonl` is a hand-curated clean run (same shape). `--check`
//! fails a run whose **deterministic** metrics (`allocs` / `bytes` /
//! `resident_bytes`) exceed budget x [`ALLOC_HEADROOM`], or whose **timing**
//! metrics (>= 1 ms baseline) exceed budget x [`TIME_HEADROOM`] - loose, because
//! wall-clock jitters run-to-run and across machines; the point is to catch
//! algorithmic blow-ups (an O(n^2) creeping back), not 20 % noise. Regenerate it
//! with `--update-budget` when a change moves a number for a real reason.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;

/// This machine's bench history (ADR-0240): one file per platform, so a
/// delta is always against a run on the same machine. Windows keeps the
/// original name; other hosts get `target/perf-history-<os>-<arch>.jsonl`.
fn history() -> String {
    let dir = std::env::var("RWG_BENCH_DIR").unwrap_or_else(|_| "target".into());
    if cfg!(windows) {
        format!("{dir}/perf-history.jsonl")
    } else {
        format!(
            "{dir}/perf-history-{}-{}.jsonl",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    }
}
const BUDGET: &str = "xtask/perf-budget.jsonl";
/// deterministic metrics: 10 % headroom over the committed budget
const ALLOC_HEADROOM: f64 = 1.10;
/// timing metrics: 3x - only an algorithmic regression clears this
const TIME_HEADROOM: f64 = 3.0;
/// timing metrics below this (ns) are pure noise; never gated
const TIME_FLOOR_NS: u64 = 1_000_000;

mod gen_keys;
#[cfg(windows)]
mod gui_smoke;
mod release;
mod samples;

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("bench") => bench(args.collect()),
        Some("release") => {
            if let Err(error) = release::run(args.collect()) {
                eprintln!("release failed: {error}");
                std::process::exit(1);
            }
        }
        Some("check-targets") => std::process::exit(check_targets()),
        Some("check-features") => std::process::exit(check_features()),
        Some("check-shots") => std::process::exit(check_shots()),
        Some("check-samples") => {
            let strict = args.any(|a| a == "--strict");
            std::process::exit(samples::run(&repo_root(), strict))
        }
        Some("coverage") => std::process::exit(coverage(args.collect())),
        Some("gen-keys") => {
            let check = args.any(|a| a == "--check");
            std::process::exit(gen_keys::run(&repo_root(), check))
        }
        #[cfg(target_os = "linux")]
        Some("gui-smoke") => {
            if std::env::var_os("DISPLAY").is_none() {
                eprintln!("gui-smoke requires DISPLAY");
                std::process::exit(1);
            }
            let status = Command::new("cargo")
                .args([
                    "test",
                    "--locked",
                    "-p",
                    "rwg-linux",
                    "--no-default-features",
                    "--features",
                    "x11,a11y,system-dialogs,system-drag-drop,clipboard-watch",
                    "--",
                    "--include-ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("RWG_LIVE_X11", "1")
                .env("RWG_BACKEND", "x11")
                .current_dir(repo_root())
                .status();
            std::process::exit(i32::from(!status.is_ok_and(|s| s.success())));
        }
        #[cfg(windows)]
        Some("gui-smoke") => std::process::exit(gui_smoke::run(&repo_root())),
        #[cfg(target_os = "macos")]
        Some("gui-smoke") => std::process::exit(gui_smoke_mac(&repo_root())),
        other => {
            eprintln!(
                "unknown task {other:?}; try `bench`, `check-features`, `check-samples`, `check-shots`, `check-targets`, `coverage`, `gen-keys`, `gui-smoke` or `release`"
            );
            std::process::exit(2);
        }
    }
}

/// Crates that must build for every target rwg means to run on - the
/// engine and everything under it, but no platform host (`rwg-win`,
/// `rwg-immersive`) and no example that opens a window.
const PORTABLE_CRATES: &[&str] = &[
    "rwg-value",
    "rwg-geom",
    "rwg-diagnostics",
    "rwg-clipboard",
    "rwg-css",
    "rwg-dom",
    "rwg-layout",
    "rwg-gfx",
    "rwg-paint",
    "rwg-text",
    "rwg-image",
    "rwg-resources",
    "rwg-engine",
    "rwg-logview",
    "rwg",
    "rwg-bench",
];

/// The engine's feature sets `check-features` tests (ADR-0197): each
/// optional part off on its own and all of them off, so code behind a
/// feature can't leak into a build without it.
const ENGINE_FEATURE_SETS: &[&str] = &[
    "clipboard-watch",
    "clipboard-watch,script",
    "vsync",
    "vsync,script",
    "tree",
    "tree,a11y",
    "vtree",
    "vtree,a11y",
    "vtree,script",
    "table,vtree,script,textarea,a11y",
    "table",
    "table,a11y",
    "table,script",
    "table,script,textarea",
    "system-drag-drop",
    "system-drag-drop,script",
    "script,rwg-script/system-drag-drop",
    "system-dialogs",
    "system-dialogs,script",
    "native-modules",
    "",
    "grid,scheme-file,textarea",
    "grid,scheme-file,script",
    "textarea",
    "textarea,script",
    "script",
    "a11y",
    "bidi",
    "rtl",
    "ua-themes",
    "portable-image",
    "animated-gif",
    "animated-gif,portable-image",
    "animated-webp",
    "animated-webp,portable-image",
    "animated-gif,animated-webp",
    "animated-gif,animated-webp,portable-image",
];

/// `rwg` builds an app may pick (`--no-default-features --features ...`):
/// with this host's platform feature (`host`: `win` on Windows, `mac` on
/// macOS, `x11` on Linux), and without it (a crate that opens no window).
const APP_FEATURE_SETS: &[&str] = &[
    #[cfg(target_os = "linux")]
    "wayland",
    #[cfg(target_os = "linux")]
    "x11,wayland",
    "script-js-debug-none",
    "host,script,script-js-debug-none",
    "clipboard-watch",
    "host,clipboard-watch",
    "host,data-object",
    "host,clipboard-watch,script",
    "vsync",
    "host,vsync,script",
    "host,vsync",
    "tree",
    "host,tree,a11y",
    "vtree",
    "host,vtree,a11y",
    "host,vtree,script",
    "host,table,vtree,script,a11y",
    "table",
    "host,table,a11y",
    "host,table,script,textarea",
    "rust-embed",
    "js-macros",
    "rust-embed,js-macros",
    "native-modules",
    "host,native-modules",
    "host,rust-embed,js-macros,system-dialogs",
    "system-drag-drop",
    "host,system-drag-drop",
    "host,system-drag-drop,script",
    "host,system-drag-drop,system-dialogs,script",
    "system-dialogs",
    "host,system-dialogs",
    "host,system-dialogs,script",
    "",
    "script,scheme-file",
    "host",
    "host,script",
    "host,textarea",
    "host,grid,scheme-file",
    "host,a11y",
    "host,bidi",
    "host,rtl",
    "host,ua-themes",
    "host,portable-image",
    "animated-gif",
    "host,animated-gif",
    "animated-webp",
    "host,animated-webp",
    "host,animated-gif,animated-webp",
];

/// The `rwg` feature of the host this runs on, for [`APP_FEATURE_SETS`].
const HOST_FEATURE: &str = if cfg!(target_os = "macos") {
    "mac"
} else if cfg!(target_os = "linux") {
    "x11"
} else {
    "win"
};

/// `cargo run -p xtask -- check-features`: the engine's tests with each of
/// its optional parts left out (`script`, `textarea`, `grid`, `a11y`,
/// `rtl`), and `rwg`
/// checked in the builds an app may choose. The default build is what
/// `cargo test --workspace` covers.
fn check_features() -> i32 {
    let root = repo_root();
    let mut failed = 0;
    let mut run = |what: &str, args: &[&str]| {
        let ok = Command::new("cargo")
            .args(args)
            .current_dir(&root)
            .status()
            .is_ok_and(|s| s.success());
        println!("{} {what}", if ok { "  ok  " } else { "  FAIL" });
        if !ok {
            failed += 1;
        }
    };
    #[cfg(target_os = "linux")]
    for backend in [
        "x11",
        "wayland",
        "wayland,data-object",
        "wayland,clipboard-watch",
        "wayland,system-drag-drop,clipboard-watch",
    ] {
        run(
            &format!("rwg-linux tests [{backend}]"),
            &[
                "test",
                "-q",
                "-p",
                "rwg-linux",
                "--lib",
                "--no-default-features",
                "--features",
                backend,
            ],
        );
    }
    for f in ENGINE_FEATURE_SETS {
        run(
            &format!("rwg-engine tests [{f}]"),
            &[
                "test",
                "-q",
                "-p",
                "rwg-engine",
                "--no-default-features",
                "--features",
                f,
            ],
        );
    }
    for f in APP_FEATURE_SETS {
        let f = &f.replace("host", HOST_FEATURE);
        run(
            &format!("rwg check [{f}]"),
            &[
                "check",
                "-q",
                "-p",
                "rwg",
                "--no-default-features",
                "--features",
                f,
            ],
        );
    }
    // Building the example in a workspace can mask a missing native host.
    for package in ["rwg-example-drag-drop", "rwg-test-drag-drop-disabled"] {
        run(package, &["check", "-q", "-p", package]);
    }
    // Test the owning crates separately; workspace feature unification can
    // otherwise hide a parser or builtin that leaks into the minimal build.
    for (package, features) in [
        ("rwg-css", ""),
        ("rwg-css", "grid"),
        ("rwg-script", ""),
        ("rwg-script", "textarea"),
        ("rwg-script", "script-js-debug-none"),
    ] {
        run(
            &format!("{package} tests [{features}]"),
            &[
                "test",
                "-q",
                "-p",
                package,
                "--no-default-features",
                "--features",
                features,
            ],
        );
    }
    run(
        "rwg-text check [backend with independently enabled layout/bidi]",
        &[
            "check",
            "-q",
            "-p",
            "rwg-text",
            "--no-default-features",
            "--features",
            "dwrite,coretext,rwg-layout/bidi",
        ],
    );
    i32::from(failed > 0)
}

/// `cargo run -p xtask -- check-shots`: whether the site's pictures match
/// their samples (`site/samples`, ADR-0198) - each drawn from the current
/// sample, none left without one. Redraw with
/// `cargo run --manifest-path site/examples/Cargo.toml -p rwg-docs-capture`.
fn check_shots() -> i32 {
    let ok = Command::new("cargo")
        .args([
            "run",
            "-q",
            "--manifest-path",
            "site/examples/Cargo.toml",
            "-p",
            "rwg-docs-capture",
            "--",
            "--check",
        ])
        .current_dir(repo_root())
        .status()
        .is_ok_and(|s| s.success());
    println!("{} site pictures", if ok { "  ok  " } else { "  FAIL" });
    i32::from(!ok)
}

/// The targets the portable crates are checked against from this host
/// (ADR-0239). The crate set builds `script`, whose QuickJS is C, so a
/// target is here only when this host has a C compiler for it: a Mac
/// builds both Apple architectures (macOS 13+ on Apple Silicon and Intel),
/// any host wasm32 with an installed LLVM (`llvm_path`). Linux needs a
/// cross toolchain no host here has.
fn port_targets() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &[
            "aarch64-apple-darwin",
            "x86_64-apple-darwin",
            "wasm32-unknown-unknown",
        ]
    } else {
        &["wasm32-unknown-unknown"]
    }
}

/// The other platform's host crates, checked from this host (ADR-0239):
/// target, crates, features. Keep C dependencies out of these checks so
/// a change on a Mac can't break the Windows host unseen, nor the other
/// way round.
fn host_checks() -> &'static [(&'static str, &'static [&'static str], &'static str)] {
    if cfg!(windows) {
        &[("aarch64-apple-darwin", &["rwg-mac"], "")]
    } else {
        const WINDOWS: &str = "x86_64-pc-windows-msvc";
        &[
            (WINDOWS, &["rwg-win"], "rwg-win/a11y,rwg-win/bidi"),
            (
                WINDOWS,
                &[
                    "rwg-immersive",
                    "rwg-clipboard",
                    "rwg-text",
                    "rwg-dwm-buttons",
                ],
                "rwg-text/bidi",
            ),
        ]
    }
}

/// PATH with an installed LLVM's `bin` first when the `clang` on PATH
/// can't build wasm32 (ADR-0219): Windows' has none, Apple's clang no
/// WebAssembly backend. `None` when no such LLVM is installed.
fn llvm_path() -> Option<std::ffi::OsString> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let clang_on_path = Command::new("clang").arg("--version").output().is_ok();
    let candidates: &[&str] = if cfg!(windows) {
        if clang_on_path {
            return Some(path);
        }
        &[r"C:\Program Files\LLVM\bin"]
    } else {
        &["/opt/homebrew/opt/llvm/bin", "/usr/local/opt/llvm/bin"]
    };
    let llvm = candidates
        .iter()
        .map(std::path::Path::new)
        .find(|p| p.join("clang").exists() || p.join("clang.exe").exists())?;
    let mut dirs = vec![llvm.to_path_buf()];
    dirs.extend(std::env::split_paths(&path));
    std::env::join_paths(dirs).ok()
}

/// `cargo run -p xtask -- check-targets`: `cargo check` the portable crate
/// set for each port target, and the other platform's host crates.
/// Catches a platform-only API slipping into the core, or a change that
/// breaks the host one isn't sitting at. Compile-only - it proves nothing
/// about runtime behaviour there (ADR-0239).
fn check_targets() -> i32 {
    let root = repo_root();
    let mut failed = Vec::new();
    let mut check =
        |target: &str, crates: &[&str], features: &str, path: Option<&std::ffi::OsStr>| {
            let mut cmd = Command::new("cargo");
            cmd.args(["check", "-q", "--target", target])
                .current_dir(&root);
            // rwg-win's test dependency enables QuickJS, which needs the
            // MSVC C toolchain. Windows CI runs those tests natively.
            cmd.arg(if crates == ["rwg-win"] {
                "--lib"
            } else {
                "--tests"
            });
            if let Some(path) = path {
                cmd.env("PATH", path);
            }
            for c in crates {
                cmd.arg("-p").arg(c);
            }
            if !features.is_empty() {
                cmd.arg("--features").arg(features);
            }
            let ok = cmd.status().is_ok_and(|s| s.success());
            let what = if crates.len() == 1 {
                crates[0].to_string()
            } else {
                format!("{} crates", crates.len())
            };
            println!("{} {target} ({what})", if ok { "  ok  " } else { "  FAIL" });
            if !ok {
                failed.push(target.to_string());
            }
        };
    for t in port_targets() {
        if t.starts_with("wasm32") {
            match llvm_path() {
                Some(path) => check(t, PORTABLE_CRATES, "", Some(&path)),
                None => {
                    println!("  skip {t}: no LLVM clang with wasm32 (macOS: `brew install llvm`)")
                }
            }
        } else {
            check(t, PORTABLE_CRATES, "", None);
        }
    }
    for (t, crates, features) in host_checks() {
        check(t, crates, features, None);
    }
    if !failed.is_empty() {
        eprintln!(
            "(a missing target? `rustup target add {}`)",
            failed.join(" ")
        );
    }
    i32::from(!failed.is_empty())
}

/// `cargo run -p xtask -- gui-smoke` on macOS (ADR-0249): build
/// `examples/smoke`, `examples/windows`, `examples/titlebar` and
/// `examples/dialog`, `examples/split-button` and `examples/calculator`,
/// compile the Swift driver
/// (`xtask/mac/gui_smoke.swift`) with `swiftc` and run it - real input,
/// window lists and the accessibility tree, checked from outside the
/// process. Screenshots go to `target/gui-smoke/`.
#[cfg(target_os = "macos")]
fn gui_smoke_mac(root: &std::path::Path) -> i32 {
    let out = root.join("target").join("gui-smoke");
    let _ = std::fs::create_dir_all(&out);
    println!(
        "building examples/smoke, examples/windows, examples/dialog, examples/titlebar, examples/split-button, examples/calculator, examples/system-dialogs, examples/drag-drop ..."
    );
    let built = Command::new("cargo")
        .args([
            "build",
            "-q",
            "-p",
            "rwg-example-smoke",
            "-p",
            "rwg-example-windows",
            "-p",
            "rwg-example-dialog",
            "-p",
            "rwg-example-titlebar",
            "-p",
            "rwg-example-split-button",
            "-p",
            "rwg-example-calculator",
            "-p",
            "rwg-example-system-dialogs",
            "-p",
            "rwg-example-drag-drop",
            "--bins",
            "--example",
            "native-drag",
        ])
        .current_dir(root)
        .status()
        .is_ok_and(|s| s.success());
    if !built {
        eprintln!("gui-smoke: build failed");
        return 1;
    }
    let driver = out.join("gui_smoke_driver");
    let compiled = Command::new("swiftc")
        .args(["-O", "-o"])
        .arg(&driver)
        .arg(root.join("xtask/mac/gui_smoke.swift"))
        .status()
        .is_ok_and(|s| s.success());
    if !compiled {
        eprintln!("gui-smoke: swiftc failed (Xcode Command Line Tools?)");
        return 1;
    }
    let bin = root.join("target").join("debug");
    Command::new(&driver)
        .arg(bin.join("smoke"))
        .arg(bin.join("windows"))
        .arg(&out)
        .arg(bin.join("titlebar-system"))
        .arg(bin.join("dialog"))
        .arg(bin.join("titlebar-sidebar"))
        .arg(bin.join("split-button"))
        .arg(bin.join("calculator"))
        .arg(bin.join("system-dialogs"))
        .arg(bin.join("drag-drop"))
        .arg(bin.join("examples/native-drag"))
        .status()
        .map_or(1, |s| s.code().unwrap_or(1))
}

/// Files excluded from the coverage report: the vendored rquickjs copies,
/// the examples and this tool.
const COVERAGE_IGNORE: &str = "rwg-rquickjs|examples|xtask";

/// `cargo run -p xtask -- coverage [--missing] [--html]` (ADR-0074): line /
/// region coverage of the whole workspace with `script` on, through
/// `cargo-llvm-cov` (install once: `cargo install cargo-llvm-cov` +
/// `rustup component add llvm-tools-preview`). `--missing` lists the
/// uncovered line numbers per file; `--html` writes a browsable report to
/// `target/llvm-cov/html`. Window procedures (`rwg-win/src/window.rs`,
/// `popup.rs`) read 0% here by design - `gui-smoke` exercises them.
fn coverage(args: Vec<String>) -> i32 {
    let root = repo_root();
    let missing = args.iter().any(|a| a == "--missing");
    let html = args.iter().any(|a| a == "--html");
    let mut cmd = Command::new("cargo");
    cmd.args([
        "llvm-cov",
        "--workspace",
        "--features",
        "rwg/script",
        "--ignore-filename-regex",
        COVERAGE_IGNORE,
    ])
    .current_dir(&root);
    if html {
        cmd.arg("--html");
    } else {
        cmd.arg("--summary-only");
    }
    if missing {
        cmd.arg("--show-missing-lines");
    }
    match cmd.status() {
        Ok(s) if s.success() => 0,
        Ok(_) => 1,
        Err(e) => {
            eprintln!(
                "coverage: can't run `cargo llvm-cov` ({e}); install it with `cargo install cargo-llvm-cov`"
            );
            1
        }
    }
}

fn repo_root() -> PathBuf {
    // xtask/ is directly under the workspace root
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn git(args: &[&str]) -> String {
    Command::new("git")
        .args(args)
        .current_dir(repo_root())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn bench(rest: Vec<String>) {
    let no_save = rest.iter().any(|a| a == "--no-save");
    let check = rest.iter().any(|a| a == "--check");
    let update_budget = rest.iter().any(|a| a == "--update-budget");
    // whole-bench repeats, each metric the median over them (ADR-0171):
    // a burst of background work spoils one run, not the result
    let runs: usize = rest
        .iter()
        .position(|a| a == "--runs")
        .and_then(|i| rest.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(3)
        .max(1);
    let sizes: Vec<String> = rest
        .iter()
        .enumerate()
        .filter(|(i, a)| {
            a.parse::<usize>().is_ok()
                && rest.get(i.wrapping_sub(1)).map(String::as_str) != Some("--runs")
        })
        .map(|(_, a)| a.clone())
        .collect();

    let commit = {
        let c = git(&["rev-parse", "--short", "HEAD"]);
        if c.is_empty() { "unknown".into() } else { c }
    };
    // uncommitted changes that could affect the numbers - ignore untracked
    // files. Local history lives outside tracked sources.
    let dirty = !git(&["status", "--porcelain", "--untracked-files=no", "--", "."]).is_empty();
    let ts = git(&["log", "-1", "--format=%cI"]); // committer date of HEAD; stable per commit
    let ts = if ts.is_empty() || dirty {
        // dirty tree: use wall clock so entries stay distinguishable
        format!("run-{}", now_secs())
    } else {
        ts
    };

    eprintln!(
        "running rwg-bench ({commit}{}) x {runs}...",
        if dirty { ", dirty" } else { "" }
    );
    let mut all: Vec<Vec<Obj>> = Vec::new();
    for _ in 0..runs {
        let mut cmd = Command::new(env!("CARGO"));
        cmd.args(["run", "-q", "-p", "rwg-bench", "--release", "--", "--json"]);
        cmd.args(&sizes);
        cmd.current_dir(repo_root());
        let out = cmd.output().expect("failed to spawn cargo");
        if !out.status.success() {
            eprintln!("{}", String::from_utf8_lossy(&out.stderr));
            std::process::exit(1);
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        all.push(
            stdout
                .lines()
                .filter(|l| l.trim_start().starts_with('{'))
                .map(parse_obj)
                .collect(),
        );
    }
    let mut new_rows = median_rows(&all);
    for o in &mut new_rows {
        o.insert("ts".into(), Val::Str(ts.clone()));
        o.insert("commit".into(), Val::Str(commit.clone()));
        o.insert("dirty".into(), Val::Bool(dirty));
    }
    if new_rows.is_empty() {
        eprintln!("no JSON rows from rwg-bench");
        std::process::exit(1);
    }

    if update_budget {
        let bpath = repo_root().join(BUDGET);
        let mut buf = String::new();
        for o in &new_rows {
            // budget rows carry only the shape that matters - drop the volatile
            // metadata (ts / commit / dirty)
            let mut b = o.clone();
            b.remove("ts");
            b.remove("commit");
            b.remove("dirty");
            buf.push_str(&write_obj(&b));
            buf.push('\n');
        }
        std::fs::write(&bpath, buf).expect("write budget");
        eprintln!("wrote {} rows to {BUDGET}", new_rows.len());
        return;
    }

    if check {
        let budget = load_rows(&repo_root().join(BUDGET));
        std::process::exit(check_budget(&budget, &new_rows));
    }

    let history = history();
    let path = repo_root().join(&history);
    let prev = load_history(&path);

    print_comparison(&prev, &new_rows);

    if no_save {
        eprintln!("\n--no-save: not writing {history}");
        return;
    }
    std::fs::create_dir_all(path.parent().unwrap()).expect("create history directory");
    let mut buf = std::fs::read_to_string(&path).unwrap_or_default();
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
    for o in &new_rows {
        buf.push_str(&write_obj(o));
        buf.push('\n');
    }
    std::fs::write(&path, buf).expect("write history");
    eprintln!("\nappended {} rows to {history}", new_rows.len());
}

/// The rows of several bench runs merged (ADR-0171): the first run's rows,
/// in its order, each numeric metric the median over the runs that have
/// the row.
fn median_rows(runs: &[Vec<Obj>]) -> Vec<Obj> {
    let key = |o: &Obj| {
        (
            o.get("nodes").and_then(Val::as_u64).unwrap_or(0),
            o.get("scenario")
                .and_then(Val::as_str)
                .unwrap_or("")
                .to_string(),
        )
    };
    let Some(first) = runs.first() else {
        return Vec::new();
    };
    first
        .iter()
        .map(|row| {
            let k = key(row);
            let same: Vec<&Obj> = runs
                .iter()
                .filter_map(|r| r.iter().find(|o| key(o) == k))
                .collect();
            let mut out = row.clone();
            for (name, v) in row {
                if name == "nodes" || v.as_u64().is_none() {
                    continue;
                }
                let mut vals: Vec<u64> = same
                    .iter()
                    .filter_map(|o| o.get(name).and_then(Val::as_u64))
                    .collect();
                vals.sort_unstable();
                out.insert(name.clone(), Val::Num(vals[vals.len() / 2]));
            }
            out
        })
        .collect()
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

// --- comparison ------------------------------------------------------

/// The previous run's rows, keyed by `(nodes, scenario)` - the newest `ts`
/// group in the file that differs from what we're about to write.
fn load_history(path: &std::path::Path) -> BTreeMap<(u64, String), Obj> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let rows: Vec<Obj> = text
        .lines()
        .filter(|l| l.trim_start().starts_with('{'))
        .map(parse_obj)
        .collect();
    let Some(last_ts) = rows
        .last()
        .and_then(|o| o.get("ts"))
        .and_then(Val::as_str)
        .map(str::to_string)
    else {
        return BTreeMap::new();
    };
    rows.into_iter()
        .filter(|o| o.get("ts").and_then(Val::as_str) == Some(last_ts.as_str()))
        .filter_map(|o| {
            let n = o.get("nodes")?.as_u64()?;
            let s = o.get("scenario")?.as_str()?.to_string();
            Some(((n, s), o))
        })
        .collect()
}

/// All rows of a jsonl file, keyed by `(nodes, scenario)` - the budget file has
/// exactly one run so no `ts` filtering.
fn load_rows(path: &std::path::Path) -> BTreeMap<(u64, String), Obj> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    text.lines()
        .filter(|l| l.trim_start().starts_with('{'))
        .map(parse_obj)
        .filter_map(|o| {
            let n = o.get("nodes")?.as_u64()?;
            let s = o.get("scenario")?.as_str()?.to_string();
            Some(((n, s), o))
        })
        .collect()
}

/// Gate this run against `budget`. Prints a PASS/FAIL line per breachable
/// metric and returns the process exit code (0 ok, 1 breach, 2 no budget).
fn check_budget(budget: &BTreeMap<(u64, String), Obj>, new: &[Obj]) -> i32 {
    if budget.is_empty() {
        eprintln!("no {BUDGET} - run `cargo run -p xtask -- bench --update-budget` first");
        return 2;
    }
    let gated = [
        ("allocs", ALLOC_HEADROOM, 0u64),
        ("bytes", ALLOC_HEADROOM, 0),
        ("resident_bytes", ALLOC_HEADROOM, 0),
        ("restyle_ns", TIME_HEADROOM, TIME_FLOOR_NS),
        ("layout_ns", TIME_HEADROOM, TIME_FLOOR_NS),
        ("paint_ns", TIME_HEADROOM, TIME_FLOOR_NS),
        ("total_ns", TIME_HEADROOM, TIME_FLOOR_NS),
    ];
    let mut failed = 0;
    let mut checked = 0;
    let mut cur_nodes = u64::MAX;
    for o in new {
        let n = o.get("nodes").and_then(Val::as_u64).unwrap_or(0);
        let sc = o.get("scenario").and_then(Val::as_str).unwrap_or("?");
        let Some(base) = budget.get(&(n, sc.to_string())) else {
            continue;
        };
        if n != cur_nodes {
            cur_nodes = n;
            println!("~{n} nodes");
        }
        for (key, mult, floor) in gated {
            let (Some(nv), Some(bv)) = (
                o.get(key).and_then(Val::as_u64),
                base.get(key).and_then(Val::as_u64),
            ) else {
                continue;
            };
            if bv == 0 || bv < floor {
                continue;
            }
            checked += 1;
            let ceil = (bv as f64 * mult) as u64;
            let over = nv > ceil;
            if over {
                failed += 1;
            }
            let show = |v: u64| {
                if key.ends_with("_ns") {
                    fmt_ns(v)
                } else if key.contains("bytes") {
                    fmt_bytes(v)
                } else {
                    v.to_string()
                }
            };
            println!(
                "  {} {sc:<22} {key:<14} {:>10}  (budget {} x {mult} = {}){}",
                if over { "FAIL" } else { "ok  " },
                show(nv),
                show(bv),
                show(ceil),
                if over {
                    format!("  ^ {:+.0}%", (nv as f64 - bv as f64) / bv as f64 * 100.0)
                } else {
                    String::new()
                },
            );
        }
    }
    println!("\n{checked} metrics checked, {failed} over budget");
    i32::from(failed > 0)
}

/// `run`'s calibration time (the `calibration` row, ADR-0171).
fn calibration_ns<'a>(rows: impl IntoIterator<Item = &'a Obj>) -> Option<u64> {
    rows.into_iter()
        .find(|o| o.get("scenario").and_then(Val::as_str) == Some("calibration"))
        .and_then(|o| o.get("total_ns"))
        .and_then(Val::as_u64)
        .filter(|&v| v > 0)
}

fn print_comparison(prev: &BTreeMap<(u64, String), Obj>, new: &[Obj]) {
    if prev.is_empty() {
        println!("(no previous run in {} - baseline)", history());
    } else {
        let anchor = prev
            .values()
            .next()
            .and_then(|o| o.get("commit"))
            .and_then(Val::as_str)
            .unwrap_or("?");
        println!("vs previous saved run ({anchor}):\n");
    }
    // the machine's state, as a note (ADR-0171): its speed doesn't move
    // every scenario alike, so it isn't a divisor
    if let (Some(n), Some(o)) = (calibration_ns(new), calibration_ns(prev.values())) {
        let pct = (n as f64 / o as f64 - 1.0) * 100.0;
        if pct.abs() > 10.0 {
            println!(
                "note: the machine's calibration is {pct:+.0}% vs the previous run -- \
                 its state differs; read timing flags with care (allocations are exact)\n"
            );
        }
    }
    let metrics = [
        ("restyle", "restyle_ns"),
        ("layout", "layout_ns"),
        ("paint", "paint_ns"),
        ("total", "total_ns"),
        ("allocs", "allocs"),
        ("bytes", "bytes"),
        ("resident", "resident_bytes"),
    ];
    let mut cur_nodes = u64::MAX;
    for o in new {
        let n = o.get("nodes").and_then(Val::as_u64).unwrap_or(0);
        let sc = o.get("scenario").and_then(Val::as_str).unwrap_or("?");
        if n != cur_nodes {
            cur_nodes = n;
            println!("~{n} nodes");
        }
        let old = prev.get(&(n, sc.to_string()));
        for (label, key) in metrics {
            let Some(nv) = o.get(key).and_then(Val::as_u64) else {
                continue;
            };
            let is_time = key.ends_with("_ns");
            let cur_s = if is_time {
                fmt_ns(nv)
            } else if key == "bytes" || key == "resident_bytes" {
                fmt_bytes(nv)
            } else {
                nv.to_string()
            };
            // wall-clock metrics jitter run-to-run and sub-ms values are all
            // noise; alloc/byte counts are deterministic, so flag them tighter.
            let thresh = if is_time { 20.0 } else { 2.0 };
            let delta = match old.and_then(|o| o.get(key)).and_then(Val::as_u64) {
                Some(ov) if ov > 0 => {
                    let pct = (nv as f64 - ov as f64) / ov as f64 * 100.0;
                    // the calibration row is a reading, not a result
                    let significant =
                        sc != "calibration" && (!is_time || nv > 1_000_000 || ov > 1_000_000);
                    let mark = if significant && pct > thresh {
                        " ^ REGRESSION"
                    } else if significant && pct < -thresh {
                        " v better"
                    } else {
                        ""
                    };
                    format!(
                        "  ({pct:+.0}% vs {}){mark}",
                        if is_time {
                            fmt_ns(ov)
                        } else if key == "bytes" || key == "resident_bytes" {
                            fmt_bytes(ov)
                        } else {
                            ov.to_string()
                        }
                    )
                }
                Some(_) => "  (was 0)".into(),
                None => String::new(),
            };
            println!("  {sc:<20} {label:<9} {cur_s:>12}{delta}");
        }
    }
}

fn fmt_ns(ns: u64) -> String {
    if ns == 0 {
        return "0".into();
    }
    if ns >= 1_000_000 {
        format!("{:.2}ms", ns as f64 / 1e6)
    } else if ns >= 1_000 {
        format!("{:.1}us", ns as f64 / 1e3)
    } else {
        format!("{ns}ns")
    }
}
fn fmt_bytes(b: u64) -> String {
    if b >= 1 << 20 {
        format!("{:.1}MiB", b as f64 / (1u64 << 20) as f64)
    } else if b >= 1 << 10 {
        format!("{:.1}KiB", b as f64 / (1u64 << 10) as f64)
    } else {
        format!("{b}B")
    }
}

// --- a tiny flat-JSON reader/writer (string | u64 | bool values) ------

#[derive(Clone, Debug)]
enum Val {
    Str(String),
    Num(u64),
    Bool(bool),
}
impl Val {
    fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_u64(&self) -> Option<u64> {
        match self {
            Val::Num(n) => Some(*n),
            _ => None,
        }
    }
}
type Obj = BTreeMap<String, Val>;

/// Flat JSON only: `{"k":123,"k2":"str","k3":true}`. No nesting, no commas
/// inside values (bench scenario names are `snake_case`), which is all this
/// history file ever contains.
fn parse_obj(line: &str) -> Obj {
    let inner = line.trim().trim_start_matches('{').trim_end_matches('}');
    inner
        .split(',')
        .filter_map(|pair| {
            let (k, v) = pair.split_once(':')?;
            let key = k.trim().trim_matches('"').to_string();
            let v = v.trim();
            let val = if let Some(s) = v.strip_prefix('"') {
                Val::Str(s.trim_end_matches('"').to_string())
            } else if v == "true" {
                Val::Bool(true)
            } else if v == "false" {
                Val::Bool(false)
            } else {
                Val::Num(v.parse().unwrap_or(0))
            };
            Some((key, val))
        })
        .collect()
}

fn write_obj(o: &Obj) -> String {
    // stable order: metadata first, then the bench fields in a fixed order
    let order = [
        "ts",
        "commit",
        "dirty",
        "nodes",
        "scenario",
        "restyle_ns",
        "layout_ns",
        "paint_ns",
        "total_ns",
        "allocs",
        "bytes",
        "resident_bytes",
    ];
    let mut s = String::from("{");
    let mut first = true;
    let emit = |k: &str, v: &Val, s: &mut String, first: &mut bool| {
        if !*first {
            s.push(',');
        }
        *first = false;
        match v {
            Val::Str(x) => {
                let _ = write!(s, "\"{k}\":\"{x}\"");
            }
            Val::Num(n) => {
                let _ = write!(s, "\"{k}\":{n}");
            }
            Val::Bool(b) => {
                let _ = write!(s, "\"{k}\":{b}");
            }
        }
    };
    for k in order {
        if let Some(v) = o.get(k) {
            emit(k, v, &mut s, &mut first);
        }
    }
    for (k, v) in o {
        if !order.contains(&k.as_str()) {
            emit(k, v, &mut s, &mut first);
        }
    }
    s.push('}');
    s
}
