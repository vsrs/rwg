//! Rehearse locally, then (only with --publish VERSION) publish the four
//! excluded forks as needed and let Cargo publish the workspace.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use toml_edit::DocumentMut;
use xshell::{Shell, cmd};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "cargo xtask release [--dry-run | --publish VERSION]";
// Only the bindings depend on another fork, so publish their sys crate first.
const FORKS: [&str; 4] = [
    "rwg-rquickjs-sys",
    "rwg-rquickjs",
    "rwg-accesskit-windows",
    "rwg-accesskit-macos",
];

pub(super) fn run(args: Vec<String>) -> Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if matches!(args.as_slice(), ["--help" | "-h"]) {
        println!("{USAGE}\nDefault: rehearse without uploading any packages.");
        return Ok(());
    }
    let publish = publish_requested(&args)?;
    let (adapter, target) = match std::env::consts::OS {
        "windows" => ("rwg-accesskit-macos", "aarch64-apple-darwin"),
        "macos" => ("rwg-accesskit-windows", "x86_64-pc-windows-msvc"),
        _ => return Err("Run release on Windows or macOS".into()),
    };
    let sh = Shell::new()?;
    sh.change_dir(super::repo_root());
    let head = publish.then(|| clean_head(&sh)).transpose()?;
    let packages = rehearse(&sh, adapter, target)?;
    let Some(head) = head else {
        println!("Verified {} packages. Nothing uploaded.", packages.len());
        return Ok(());
    };
    if packages.get("rwg").map(String::as_str) != Some(env!("CARGO_PKG_VERSION")) {
        return Err("The packaged rwg version does not match the requested release".into());
    }

    let steps = publish_steps(&sh, adapter, target, |name| {
        let version = packages
            .get(name)
            .ok_or_else(|| format!("Missing fork {name}"))?;
        published(&sh, name, version)
    })?;
    for step in steps {
        if clean_head(&sh)? != head {
            return Err("Checkout changed during release".into());
        }
        step.run()?;
    }
    Ok(())
}

fn publish_requested(args: &[&str]) -> Result<bool> {
    match args {
        [] | ["--dry-run"] => Ok(false),
        ["--publish", env!("CARGO_PKG_VERSION")] => Ok(true),
        ["--publish", _] => Err("--publish requires the exact rwg version".into()),
        _ => Err(USAGE.into()),
    }
}

fn publish_steps<'a>(
    sh: &'a Shell,
    adapter: &str,
    target: &str,
    is_published: impl Fn(&str) -> Result<bool>,
) -> Result<Vec<xshell::Cmd<'a>>> {
    let mut steps = Vec::new();
    for name in FORKS {
        if is_published(name)? {
            continue;
        }
        let manifest = format!("crates/{name}/Cargo.toml");
        let flags: &[&str] = if name == adapter {
            &["--target", target]
        } else {
            &[]
        };
        steps.push(cmd!(sh, "cargo publish --registry crates-io --target-dir target --manifest-path {manifest} {flags...}"));
    }
    steps.push(cmd!(sh, "cargo publish --workspace --registry crates-io"));
    Ok(steps)
}

// All four names share the same sparse index prefix. Only 404 means a new
// crate. Fail before uploading anything on network errors or yanked versions.
fn published(sh: &Shell, name: &str, version: &str) -> Result<bool> {
    let url = format!("https://index.crates.io/rw/g-/{name}");
    let status = r"\n%{http_code}";
    let response = cmd!(sh, "curl -q -sS --max-time 30 --write-out {status} {url}").read()?;
    check_index(&response, name, version)
}

fn check_index(response: &str, name: &str, version: &str) -> Result<bool> {
    match response.rsplit_once('\n') {
        Some((_, "404")) => Ok(false),
        Some((body, "200")) => {
            for line in body.lines() {
                let entry: Value = serde_json::from_str(line)?;
                if entry["vers"] == version {
                    if entry["yanked"] != false {
                        return Err(format!("{name} {version} is yanked").into());
                    }
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Err(format!("Could not check {name} {version} on crates.io").into()),
    }
}

fn rehearse(sh: &Shell, adapter: &str, target: &str) -> Result<BTreeMap<String, String>> {
    // xshell reuses directory names. A fresh URL avoids reusing cached sources.
    let temp = sh.create_temp_dir()?;
    let id = std::time::UNIX_EPOCH.elapsed()?.as_nanos();
    let dir = sh.create_dir(temp.path().join(format!("rwg-{id}")))?;
    // Before the first release Cargo needs the forks in the same workspace
    // to resolve unpublished dependencies. The checkout stays untouched.
    let mut manifest: DocumentMut = sh.read_file("Cargo.toml")?.parse()?;
    let workspace = manifest["workspace"]
        .as_table_mut()
        .ok_or("Missing workspace")?;
    workspace.remove("exclude");
    workspace["members"] = toml_edit::value(["crates/*"].into_iter().collect::<toml_edit::Array>());
    sh.write_file(dir.join("Cargo.toml"), manifest.to_string())?;
    let files = cmd!(
        sh,
        "git ls-files -z --cached --others --exclude-standard -- crates Cargo.lock LICENSE.md"
    )
    .read()?;
    for file in files.split_terminator('\0') {
        let dest = dir.join(file);
        sh.create_dir(dest.parent().unwrap())?;
        sh.copy_file(file, dest)?;
    }
    let _cwd = sh.push_dir(&dir);
    cmd!(
        sh,
        "cargo publish --workspace --registry crates-io --dry-run --no-verify --target-dir target"
    )
    .run()?;
    let registry = dir.join("target/package/tmp-registry");
    let packages = prepare_registry(sh, &registry)?;
    check_consumer(sh, &dir, adapter, target)?;
    Ok(packages)
}

fn prepare_registry(sh: &Shell, registry: &Path) -> Result<BTreeMap<String, String>> {
    let mut pending = vec![registry.join("index")];
    let mut packages = BTreeMap::new();
    let mut entries = Vec::new();
    while let Some(dir) = pending.pop() {
        for path in sh.read_dir(dir)? {
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let entry: Value = serde_json::from_str(&sh.read_file(&path)?)?;
            let name = entry["name"].as_str().ok_or("Missing crate name")?;
            let version = entry["vers"].as_str().ok_or("Missing crate version")?;
            packages.insert(name.to_owned(), version.to_owned());
            entries.push((path, entry));
        }
    }
    // Redirect only internal dependencies to the temporary registry.
    for (path, mut entry) in entries {
        for dep in entry["deps"]
            .as_array_mut()
            .ok_or("Missing registry dependencies")?
        {
            let name = dep["package"]
                .as_str()
                .or_else(|| dep["name"].as_str())
                .ok_or("Missing dependency name")?;
            if let Some(version) = packages.get(name) {
                if dep["req"] != format!("={version}") {
                    return Err(format!(
                        "Expected {name} pinned to ={version} in {}",
                        path.display()
                    )
                    .into());
                }
                dep["registry"] = Value::Null;
            }
        }
        sh.write_file(path, format!("{entry}\n"))?;
    }
    Ok(packages)
}

fn check_consumer(sh: &Shell, dir: &Path, adapter: &str, target: &str) -> Result<()> {
    let registry = dir.join("target/package/tmp-registry");
    let index = url::Url::from_file_path(&registry).map_err(|_| "Invalid registry path")?;
    let readme = sh.read_file(dir.join("crates/rwg/README.md"))?;
    let example = readme
        .split_once("```rust")
        .and_then(|(_, s)| s.split_once("```"))
        .ok_or("Missing Rust example in rwg README")?
        .0;
    let _cwd = sh.push_dir(sh.create_dir(dir.join("consumer"))?);
    sh.write_file(
        ".cargo/config.toml",
        format!(
            r#"
[registries.rehearsal]
index = "{index}"
[source.rehearsal]
registry = "{index}"
replace-with = "archives"
[source.archives]
local-registry = "../target/package/tmp-registry"
"#
        ),
    )?;
    sh.write_file(
        "Cargo.toml",
        r#"[workspace]
[package]
name = "consumer"
version = "0.0.0"
edition = "2024"
"#,
    )?;
    sh.write_file("src/main.rs", example)?;
    cmd!(sh, "cargo add rwg --registry rehearsal").run()?;
    cmd!(sh, "cargo build --locked").run()?;
    cmd!(
        sh,
        "cargo check --features rwg/js-macros,rwg/native-modules,rwg/rust-embed"
    )
    .run()?;
    cmd!(sh, "cargo build -p {adapter} --target {target}").run()?;
    Ok(())
}

fn clean_head(sh: &Shell) -> Result<String> {
    let head = cmd!(sh, "git rev-parse HEAD").read()?;
    if !cmd!(sh, "git status --porcelain --untracked-files=normal")
        .read()?
        .is_empty()
    {
        return Err("Publishing requires a clean checkout".into());
    }
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_version_allows_uploads() -> Result<()> {
        let version = env!("CARGO_PKG_VERSION");
        assert!(!publish_requested(&[])?);
        assert!(!publish_requested(&["--dry-run"])?);
        assert!(publish_requested(&["--publish", version])?);
        assert!(publish_requested(&["--publish", "wrong"]).is_err());
        assert!(publish_requested(&["--dry-run", "--publish", version]).is_err());
        assert!(publish_requested(&["--publish", version, "--dry-run"]).is_err());
        Ok(())
    }

    #[test]
    fn only_skip_an_available_fork_version() -> Result<()> {
        let check = |response| check_index(response, "rwg-rquickjs", "0.14.0");
        assert!(!check("missing\n404")?);
        assert!(!check("{\"vers\":\"0.13.0\",\"yanked\":false}\n200")?);
        assert!(check("{\"vers\":\"0.14.0\",\"yanked\":false}\n200")?);
        assert!(check("{\"vers\":\"0.14.0\",\"yanked\":true}\n200").is_err());
        assert!(check("unavailable\n503").is_err());
        Ok(())
    }

    #[test]
    fn forks_precede_a_single_workspace_publish() -> Result<()> {
        let sh = Shell::new()?;
        let plan = |skip: fn(&str) -> Result<bool>| -> Result<Vec<String>> {
            Ok(
                publish_steps(&sh, "rwg-accesskit-macos", "aarch64-apple-darwin", skip)?
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            )
        };
        let steps = plan(|_| Ok(false))?;
        assert_eq!(steps.len(), 5);
        for (step, name) in steps.iter().zip(FORKS) {
            assert!(step.contains(&format!("crates/{name}/Cargo.toml")));
        }
        assert!(steps[3].contains("--target aarch64-apple-darwin"));
        assert_eq!(steps[4], "cargo publish --workspace --registry crates-io");
        assert_eq!(plan(|name| Ok(name == FORKS[0]))?, steps[1..]);
        assert_eq!(plan(|_| Ok(true))?, steps[4..]);
        assert!(plan(|_| Err("index unavailable".into())).is_err());
        Ok(())
    }
}
