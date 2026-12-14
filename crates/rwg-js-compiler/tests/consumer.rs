//! Real Cargo fixtures: run explicitly so nested builds use their own target lock.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Instant,
};

fn build(root: &Path, target: &Path, name: &str, args: &[&str]) -> PathBuf {
    let start = Instant::now();
    let output = Command::new(env!("CARGO"))
        .args([
            "build",
            "--offline",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(target)
        .args(args)
        .output()
        .unwrap();
    fs::write(root.join(format!("{name}.log")), &output.stderr).unwrap();
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    println!(
        "consumer_build {name} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|row| {
            if row["target"]["name"] == "bytecode-fixture" {
                row["executable"].as_str().map(PathBuf::from)
            } else {
                None
            }
        })
        .expect("consumer executable")
}

fn run(exe: &Path) -> String {
    let output = Command::new(exe).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "real Cargo consumer profile, packaging, rename and rebuild verification"]
fn consumer_profiles_and_rebuilds() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let root = repo.join("target").join(format!(
        "bytecode-consumer-{} with space",
        std::process::id()
    ));
    let target = repo.join("target/bytecode-consumer-build");
    fs::create_dir_all(root.join("assets/modules")).unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    let manifest = format!(
        r#"
[package]
name = "bytecode-fixture"
version = "0.0.0"
edition = "2024"
[workspace]
[dependencies]
ui = {{ package = "rwg", path = "{repo}/crates/rwg", default-features = false, features = ["js-macros", "rust-embed"] }}
rust-embed = {{ version = "8" }}
[build-dependencies]
rwg-js-compiler = {{ path = "{repo}/crates/rwg-js-compiler" }}
[features]
force = []
source = []
debug-embed = ["rust-embed/debug-embed"]
[profile.release-debug]
inherits = "release"
debug-assertions = true
"#,
        repo = repo.to_str().unwrap().replace('\\', "/")
    );
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    fs::write(root.join("assets/modules/a.js"), "export const value=1;").unwrap();
    fs::write(root.join("assets/allowed.txt"), "ordinary resource").unwrap();
    fs::write(root.join("assets/extra.txt"), "filter rebuild resource").unwrap();
    fs::write(root.join("assets/blocked.txt"), "private resource").unwrap();
    fs::write(
        root.join("assets/unselected.js"),
        "not valid JS: ordinary resource",
    )
    .unwrap();
    fs::write(root.join("assets/plain.js"), "globalThis.plain=true;").unwrap();
    fs::write(root.join("assets/caf\u{e9} [1].txt"), "unicode resource").unwrap();
    fs::write(root.join("macro.js"), "globalThis.marker='one';").unwrap();
    fs::write(
        root.join("build.rs"),
        r#"
fn main() {
    let mut assets=rwg_js_compiler::Assets::new("assets").modules("modules/**/*.js")
        .include("**/*.txt").include("plain.js").exclude("blocked.txt").exclude("modules/**");
    if std::env::var_os("CARGO_FEATURE_FORCE").is_some(){assets=assets.bytecode(true);}
    if std::env::var_os("CARGO_FEATURE_SOURCE").is_some(){assets=assets.bytecode(false);}
    assets.prepare("FIRST").unwrap();
    rwg_js_compiler::Assets::new("assets").modules("modules/**/*.js")
        .include("**/*.txt").exclude("blocked.txt").bytecode(false).prepare("SECOND").unwrap();
    rwg_js_compiler::Assets::new("assets").bytecode(false).prepare("ALL").unwrap();
}
"#,
    )
    .unwrap();
    fs::write(root.join("src/main.rs"), r#"
use ui::resources::AppAssets;
#[derive(ui::Embed)]
#[folder="$FIRST"]
struct Assets;
#[derive(ui::Embed)]
#[folder="$SECOND"]
struct Second;
#[derive(ui::Embed)]
#[folder="${FIRST}"]
struct Ordinary;
#[derive(ui::Embed)]
#[folder="$FIRST"]
struct Executable;
#[derive(ui::Embed)]
#[folder="$ALL"]
struct Unfiltered;
fn main(){
    if std::env::args().any(|a|a=="--missing") {
        assert!(Assets::get("modules/a.js").is_none()); return;
    }
    let body=Assets::get("modules/a.js").unwrap();
    assert_eq!(Ordinary::get("modules/a.js"),Some(body.clone()));
    assert_eq!(Executable::get("modules/a.js"),Some(body.clone()));
    assert!(Unfiltered::get("unselected.js").is_some());
    assert!(Unfiltered::get("blocked.txt").is_some());
    assert!(Unfiltered::get(".rwg-assets.json").is_none());
    assert!(Assets.get("blocked.txt").is_none());
    assert!(Assets::get("unselected.js").is_none());
    assert!(Assets::get(".rwg-assets.json").is_none());
    assert_eq!(Assets::get("allowed.txt").unwrap().bytes,b"ordinary resource");
    assert_eq!(Assets::get("caf\u{e9} [1].txt").unwrap().bytes,b"unicode resource");
    assert_eq!(Assets::get("plain.js").unwrap().content_type.as_deref(),Some("text/javascript"));
    assert!(!Second::get("modules/a.js").unwrap().bytes.starts_with(b"RWGQJBC\0"));
    let mut names=Assets::iter().collect::<Vec<_>>();
    let count=names.len(); names.sort(); names.dedup();
    assert_eq!(count,names.len());
    assert!(names.iter().all(|n|n!=".rwg-assets.json" && n!="blocked.txt" && n!="unselected.js"));
    assert!(!std::path::Path::new(env!("FIRST")).join("allowed.txt").exists());
    let single=ui::include_js!("macro.js",script).into_response();
    let checksum=|bytes:&[u8]| bytes.iter().map(|b|u64::from(*b)).sum::<u64>();
    let expected=!cfg!(feature="source") && (cfg!(feature="force") || !cfg!(debug_assertions));
    assert_eq!(body.bytes.starts_with(b"RWGQJBC\0"),expected);
    assert_eq!(single.bytes.starts_with(b"RWGQJBC\0"),!cfg!(debug_assertions));
    assert_ne!(env!("FIRST"),env!("SECOND"));
    assert!(option_env!("FIRST_MANIFEST").is_none());
    assert!(option_env!("SECOND_MANIFEST").is_none());
    let extra=Assets::get("extra.txt").map_or(0,|r|checksum(&r.bytes));
    println!("body={} macro={} files={} extra={extra} names={names:?} prepared={}",checksum(&body.bytes),checksum(&single.bytes),count,env!("FIRST"));
}
"#).unwrap();
    let exe = build(&root, &target, "debug", &[]);
    let before = run(&exe);
    fs::write(root.join("assets/modules/a.js"), "export const value=42;").unwrap();
    let after = run(&exe);
    assert_ne!(
        before, after,
        "Debug directory must read current files without a rebuild"
    );
    fs::write(root.join("assets/new.txt"), "discovered without rebuilding").unwrap();
    assert_ne!(
        after,
        run(&exe),
        "Debug filters must discover new ordinary files on disk"
    );
    fs::remove_file(root.join("assets/new.txt")).unwrap();
    assert_eq!(after, run(&exe));
    let exe = build(&root, &target, "debug-assets-refresh", &[]);
    assert_eq!(after, run(&exe));
    fs::remove_file(root.join("macro.js")).unwrap();
    assert_eq!(
        after,
        run(&exe),
        "included source must work without its original runtime file"
    );
    fs::write(root.join("macro.js"), "globalThis.marker='two';").unwrap();
    assert_eq!(
        after,
        run(&exe),
        "macro inclusion must remain compiled into this executable"
    );
    let rebuilt = build(&root, &target, "debug-rebuild", &[]);
    assert_ne!(
        after,
        run(&rebuilt),
        "JS-only edit must refresh macro inclusion"
    );
    for (name, args) in [
        ("forced-debug-disk", vec!["--features", "force"]),
        ("forced-debug", vec!["--features", "force,debug-embed"]),
        ("debug-embed-source", vec!["--features", "debug-embed"]),
        ("release", vec!["--release"]),
        ("release-source", vec!["--release", "--features", "source"]),
        ("explicit-source-wins", vec!["--features", "force,source"]),
        ("custom-profile", vec!["--profile", "release-debug"]),
    ] {
        let exe = build(&root, &target, name, &args);
        let output = run(&exe);
        if name == "forced-debug-disk" {
            let directory = output.trim().split_once("prepared=").unwrap().1;
            let path = Path::new(directory).join("modules/a.js");
            let bytes = fs::read(&path).unwrap();
            fs::remove_file(&path).unwrap();
            assert!(
                Command::new(&exe)
                    .arg("--missing")
                    .status()
                    .unwrap()
                    .success(),
                "must not fall back to source when a prepared artifact is missing"
            );
            fs::write(path, bytes).unwrap();
        }
        if name == "forced-debug"
            || name == "debug-embed-source"
            || name == "release"
            || name == "release-source"
        {
            fs::rename(root.join("assets"), root.join("assets-away")).unwrap();
            assert_eq!(
                output,
                run(&exe),
                "embedded resources must work without the original directory"
            );
            fs::rename(root.join("assets-away"), root.join("assets")).unwrap();
        }
    }
    let exe = build(&root, &target, "release-before-add", &["--release"]);
    let old = run(&exe);
    fs::write(root.join("macro.js"), "globalThis.marker='three';").unwrap();
    let exe = build(&root, &target, "release-macro-rebuild", &["--release"]);
    let before = run(&exe);
    assert_ne!(
        old, before,
        "JS-only edit must refresh serialized macro bytecode"
    );
    fs::write(
        root.join("assets/modules/new.js"),
        "export const newValue=7;",
    )
    .unwrap();
    let exe = build(&root, &target, "release-add", &["--release"]);
    assert_ne!(before, run(&exe), "new assets must be discovered");
    fs::rename(
        root.join("assets/modules/new.js"),
        root.join("assets/modules/renamed.js"),
    )
    .unwrap();
    build(&root, &target, "release-rename", &["--release"]);
    fs::remove_file(root.join("assets/modules/renamed.js")).unwrap();
    let exe = build(&root, &target, "release-delete", &["--release"]);
    assert_eq!(
        before,
        run(&exe),
        "deleted assets must leave no stale packaged file"
    );
    fs::write(root.join("assets/new-ordinary.txt"), "ordinary addition").unwrap();
    let exe = build(&root, &target, "release-add-ordinary", &["--release"]);
    let added = run(&exe);
    assert_ne!(
        before, added,
        "ordinary additions must rebuild even when metadata is unchanged"
    );
    fs::rename(
        root.join("assets/new-ordinary.txt"),
        root.join("assets/renamed-ordinary.txt"),
    )
    .unwrap();
    let exe = build(&root, &target, "release-rename-ordinary", &["--release"]);
    assert_ne!(
        added,
        run(&exe),
        "ordinary renames must update public paths"
    );
    fs::remove_file(root.join("assets/renamed-ordinary.txt")).unwrap();
    let exe = build(&root, &target, "release-delete-ordinary", &["--release"]);
    assert_eq!(before, run(&exe));
    fs::write(root.join("assets/extra.txt"), "changed ordinary contents").unwrap();
    let exe = build(&root, &target, "release-edit-ordinary", &["--release"]);
    assert_ne!(before, run(&exe));
    fs::write(root.join("assets/extra.txt"), "filter rebuild resource").unwrap();
    let exe = build(&root, &target, "release-restore-ordinary", &["--release"]);
    assert_eq!(before, run(&exe));
    let script = fs::read_to_string(root.join("build.rs")).unwrap();
    fs::write(
        root.join("build.rs"),
        script.replace(
            "exclude(\"blocked.txt\")",
            "exclude(\"blocked.txt\").exclude(\"extra.txt\")",
        ),
    )
    .unwrap();
    let exe = build(&root, &target, "release-filter-change", &["--release"]);
    assert_ne!(
        before,
        run(&exe),
        "filter-only edits must change the resource set"
    );
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        manifest
            .replace("rust-embed = { version = \"8\" }\n", "")
            .replace(
                "debug-embed = [\"rust-embed/debug-embed\"]",
                "debug-embed = []",
            ),
    )
    .unwrap();
    let exe = build(&root, &target, "without-direct-rust-embed", &[]);
    let output = run(&exe);
    let directory = output.trim().split_once("prepared=").unwrap().1;
    let path = Path::new(directory).join(".rwg-assets.json");
    let original = fs::read(&path).unwrap();
    let mut metadata: serde_json::Value = serde_json::from_slice(&original).unwrap();
    metadata["version"] = serde_json::json!(2);
    fs::write(&path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let invalid = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .output()
        .unwrap();
    fs::write(&path, original).unwrap();
    assert!(
        !invalid.status.success(),
        "metadata-only changes must trigger macro expansion"
    );
    assert!(
        String::from_utf8_lossy(&invalid.stderr).contains("unsupported .rwg-assets.json version 2")
    );
    let exe = build(&root, &target, "metadata-restored", &[]);
    assert_eq!(output, run(&exe));
    println!("consumer fixture: {}", root.display());
}
