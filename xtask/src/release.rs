//! Rehearse locally, then (only with --publish VERSION) publish the four
//! excluded forks as needed and let Cargo publish the workspace.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};
use toml_edit::DocumentMut;
use xshell::{Shell, cmd};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const USAGE: &str = "cargo xtask release [--dry-run | --publish VERSION] [--skip-consumer-build]";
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
        println!(
            "{USAGE}\nDefault: rehearse without uploading any packages.\n\
             --skip-consumer-build skips the README build and optional feature check.\n\
             Packaging, version checks and the cross-target adapter build still run."
        );
        return Ok(());
    }
    let options = parse_options(&args)?;
    let (adapter, target) = match std::env::consts::OS {
        "windows" => ("rwg-accesskit-macos", "aarch64-apple-darwin"),
        "macos" => ("rwg-accesskit-windows", "x86_64-pc-windows-msvc"),
        _ => return Err("Run release on Windows or macOS".into()),
    };
    let sh = Shell::new()?;
    sh.change_dir(super::repo_root());
    let head = options.publish.then(|| clean_head(&sh)).transpose()?;
    let packages = rehearse(&sh, adapter, target, options.skip_consumer_build)?;
    let Some(head) = head else {
        println!("Verified {} packages. Nothing uploaded.", packages.len());
        return Ok(());
    };
    if packages.get("rwg").map(String::as_str) != Some(env!("CARGO_PKG_VERSION")) {
        return Err("The packaged rwg version does not match the requested release".into());
    }

    publish_with_retry(
        || {
            publish_steps(&sh, adapter, target, &packages, |name, version| {
                published(&sh, name, version)
            })
        },
        |step| {
            if clean_head(&sh)? != head {
                return Err("Checkout changed during release".into());
            }
            eprintln!("$ {step}");
            let output = step.ignore_status().output()?;
            print!("{}", String::from_utf8_lossy(&output.stdout));
            let stderr = String::from_utf8_lossy(&output.stderr);
            eprint!("{stderr}");
            if output.status.success() {
                Ok(None)
            } else if let Some(wait) = retry_delay(&stderr, SystemTime::now()) {
                Ok(Some(wait))
            } else {
                Err(format!("cargo publish failed ({})", output.status).into())
            }
        },
        std::thread::sleep,
    )
}

struct Options {
    publish: bool,
    skip_consumer_build: bool,
}

fn parse_options(args: &[&str]) -> Result<Options> {
    let (mode, skip_consumer_build) = match args {
        ["--skip-consumer-build", rest @ ..] | [rest @ .., "--skip-consumer-build"] => (rest, true),
        _ => (args, false),
    };
    let publish = match mode {
        [] | ["--dry-run"] => false,
        ["--publish", env!("CARGO_PKG_VERSION")] => true,
        ["--publish", _] => return Err("--publish requires the exact rwg version".into()),
        _ => return Err(USAGE.into()),
    };
    Ok(Options {
        publish,
        skip_consumer_build,
    })
}

// Cargo may upload several crates before a rate limit stops the workspace.
// Rebuild the plan from the index after waiting, including on manual restarts.
fn publish_with_retry<'a>(
    mut plan: impl FnMut() -> Result<Vec<xshell::Cmd<'a>>>,
    mut upload: impl FnMut(xshell::Cmd<'a>) -> Result<Option<Duration>>,
    mut sleep: impl FnMut(Duration),
) -> Result<()> {
    'retry: loop {
        let steps = plan()?;
        if steps.is_empty() {
            println!("All requested versions are already on crates.io.");
        }
        for step in steps {
            if let Some(wait) = upload(step)? {
                eprintln!(
                    "crates.io rate limit. Rechecking the index in {}s.",
                    wait.as_secs()
                );
                sleep(wait);
                continue 'retry;
            }
        }
        return Ok(());
    }
}

fn retry_delay(stderr: &str, now: SystemTime) -> Option<Duration> {
    // Cargo can print the crates.io error detail without the HTTP status.
    let error = stderr
        .rsplit_once("\nerror: ")
        .map_or(stderr, |(_, last)| last);
    if !error.contains("429 Too Many Requests")
        && !error.contains("status code 429")
        && !error.contains("HTTP 429")
        && !error.contains("HTTP/2 429")
        && !error.contains("HTTP/1.1 429")
        && !error.contains("You have published too many")
    {
        return None;
    }
    let after = error
        .split_once("Please try again after ")
        .and_then(|(_, rest)| rest.split_inclusive(" GMT").next())
        .or_else(|| {
            error.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.trim()
                    .eq_ignore_ascii_case("retry-after")
                    .then(|| value.trim())
            })
        });
    let delay = after.and_then(|value| {
        if let Ok(seconds) = value.parse::<u64>() {
            return Some(Duration::from_secs(seconds));
        }
        let until = httpdate::parse_http_date(value).ok()?;
        Some(until.duration_since(now).unwrap_or_default())
    });
    // New crate quota refills every ten minutes. Allow for clock skew
    // and propagation to the sparse index, even on a stale retry date.
    Some(
        delay
            .unwrap_or(Duration::from_secs(600))
            .saturating_add(Duration::from_secs(5)),
    )
}

fn publish_steps<'a>(
    sh: &'a Shell,
    adapter: &str,
    target: &str,
    packages: &BTreeMap<String, String>,
    is_published: impl Fn(&str, &str) -> Result<bool>,
) -> Result<Vec<xshell::Cmd<'a>>> {
    let mut steps = Vec::new();
    for name in FORKS {
        let version = packages
            .get(name)
            .ok_or_else(|| format!("Missing fork {name}"))?;
        if is_published(name, version)? {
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
    let mut workspace = cmd!(sh, "cargo publish --workspace --registry crates-io");
    let mut pending = false;
    for (name, version) in packages {
        if FORKS.contains(&name.as_str()) {
            continue;
        }
        if is_published(name, version)? {
            workspace = workspace.arg("--exclude").arg(name);
        } else {
            pending = true;
        }
    }
    if pending {
        steps.push(workspace);
    }
    Ok(steps)
}

fn index_path(name: &str) -> String {
    match name {
        "rwg" => "3/r/rwg".into(),
        _ => format!("rw/g-/{name}"),
    }
}

fn published(sh: &Shell, name: &str, version: &str) -> Result<bool> {
    let url = format!("https://index.crates.io/{}", index_path(name));
    // curl can rewind a file on retry. With a pipe, an earlier HTTP error
    // body could be prepended to the successful index response.
    let temp = sh.create_temp_dir()?;
    let body = temp.path().join("entry");
    let format = "%{http_code}";
    let status = cmd!(
        sh,
        "curl -q -sS --retry 3 --max-time 30 --output {body} --write-out {format} {url}"
    )
    .read()?;
    check_index(&format!("{}\n{status}", sh.read_file(body)?), name, version)
}

fn check_index(response: &str, name: &str, version: &str) -> Result<bool> {
    match response.rsplit_once('\n') {
        Some((_, "404")) => Ok(false),
        Some((body, "200")) if !body.trim().is_empty() => {
            for line in body.lines() {
                let entry: Value = serde_json::from_str(line)?;
                if entry["vers"].as_str().ok_or("Missing registry version")? == version {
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

fn rehearse(
    sh: &Shell,
    adapter: &str,
    target: &str,
    skip_consumer_build: bool,
) -> Result<BTreeMap<String, String>> {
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
    // Publishing skips existing forks. Rehearse with those exact crates.io
    // archives too, or a new API in an unversioned local edit can hide a
    // broken consumer build.
    let mut existing = BTreeMap::new();
    let mut package = cmd!(
        sh,
        "cargo publish --workspace --registry crates-io --dry-run --no-verify --target-dir target"
    );
    for name in FORKS {
        let manifest: DocumentMut = sh.read_file(format!("crates/{name}/Cargo.toml"))?.parse()?;
        let version = manifest["package"]["version"]
            .as_str()
            .ok_or("Missing fork version")?;
        if published(sh, name, version)? {
            eprintln!("Using {name} {version} from crates.io");
            existing.insert(name.to_owned(), version.to_owned());
            package = package.arg("--exclude").arg(name);
        }
    }
    package.run()?;
    let registry = dir.join("target/package/tmp-registry");
    let packages = prepare_registry(sh, &registry, existing)?;
    check_consumer(sh, &dir, adapter, target, skip_consumer_build)?;
    Ok(packages)
}

fn prepare_registry(
    sh: &Shell,
    registry: &Path,
    existing: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>> {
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
    // Check pins for both sources, but redirect only the staged packages.
    packages.extend(existing.clone());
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
                if !existing.contains_key(name) {
                    dep["registry"] = Value::Null;
                }
            }
        }
        sh.write_file(path, format!("{entry}\n"))?;
    }
    Ok(packages)
}

fn check_consumer(
    sh: &Shell,
    dir: &Path,
    adapter: &str,
    target: &str,
    skip_consumer_build: bool,
) -> Result<()> {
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
    if skip_consumer_build {
        eprintln!("Skipping the README build and optional feature check.");
    } else {
        cmd!(sh, "cargo build --locked").run()?;
        cmd!(
            sh,
            "cargo check --features rwg/js-macros,rwg/native-modules,rwg/rust-embed"
        )
        .run()?;
    }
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
        assert!(!parse_options(&[])?.publish);
        assert!(!parse_options(&["--dry-run"])?.publish);
        assert!(parse_options(&["--publish", version])?.publish);
        assert!(parse_options(&["--publish", "wrong"]).is_err());
        assert!(parse_options(&["--dry-run", "--publish", version]).is_err());
        assert!(parse_options(&["--publish", version, "--dry-run"]).is_err());
        Ok(())
    }

    #[test]
    fn skipping_the_consumer_does_not_authorize_uploads() -> Result<()> {
        let version = env!("CARGO_PKG_VERSION");
        let skip = "--skip-consumer-build";
        assert!(!parse_options(&[])?.skip_consumer_build);
        assert!(!parse_options(&["--publish", version])?.skip_consumer_build);
        for args in [&[skip][..], &[skip, "--dry-run"], &["--dry-run", skip]] {
            let options = parse_options(args)?;
            assert!(options.skip_consumer_build && !options.publish);
        }
        for args in [[skip, "--publish", version], ["--publish", version, skip]] {
            let options = parse_options(&args)?;
            assert!(options.skip_consumer_build && options.publish);
        }
        assert!(parse_options(&[skip, "--publish", "wrong"]).is_err());
        assert!(parse_options(&[skip, skip]).is_err());
        assert!(parse_options(&["--publish", skip]).is_err());
        assert!(parse_options(&[skip, "--dry-run", "--publish", version]).is_err());
        Ok(())
    }

    #[test]
    fn only_skip_an_available_version() -> Result<()> {
        assert_eq!(index_path("rwg"), "3/r/rwg");
        assert_eq!(index_path("rwg-layout"), "rw/g-/rwg-layout");
        let check = |response| check_index(response, "rwg-rquickjs", "0.14.0");
        assert!(!check("missing\n404")?);
        assert!(!check("{\"vers\":\"0.13.0\",\"yanked\":false}\n200")?);
        assert!(check("{\"vers\":\"0.14.0\",\"yanked\":false}\n200")?);
        assert!(check("{\"vers\":\"0.14.0\",\"yanked\":true}\n200").is_err());
        assert!(check("unavailable\n503").is_err());
        assert!(check("\n200").is_err());
        assert!(check("{}\n200").is_err());
        Ok(())
    }

    fn packages() -> BTreeMap<String, String> {
        FORKS
            .into_iter()
            .chain(["rwg", "rwg-geom", "rwg-layout"])
            .map(|name| (name.to_owned(), "0.1.0".to_owned()))
            .collect()
    }

    #[test]
    fn rehearsal_uses_published_forks_and_checks_their_pins() -> Result<()> {
        let sh = Shell::new()?;
        let temp = sh.create_temp_dir()?;
        let index = sh.create_dir(temp.path().join("index"))?;
        let path = index.join("compiler");
        sh.write_file(
            &path,
            r#"{"name":"rwg-js-compiler","vers":"0.1.2","deps":[
            {"name":"rwg-rquickjs","req":"=0.14.0","registry":"crates.io"},
            {"name":"rwg-value","req":"=0.1.2","registry":"crates.io"}
        ]}"#,
        )?;
        sh.write_file(
            index.join("value"),
            r#"{"name":"rwg-value","vers":"0.1.2","deps":[]}"#,
        )?;
        let forks =
            |version: &str| BTreeMap::from([("rwg-rquickjs".to_owned(), version.to_owned())]);
        let packages = prepare_registry(&sh, temp.path(), forks("0.14.0"))?;
        assert_eq!(packages["rwg-rquickjs"], "0.14.0");
        let entry: Value = serde_json::from_str(&sh.read_file(&path)?)?;
        assert_eq!(entry["deps"][0]["registry"], "crates.io");
        assert_eq!(entry["deps"][1]["registry"], Value::Null);
        let error = prepare_registry(&sh, temp.path(), forks("0.14.1")).unwrap_err();
        assert!(error.to_string().contains("rwg-rquickjs pinned to =0.14.1"));
        Ok(())
    }

    #[test]
    fn forks_precede_a_single_workspace_publish() -> Result<()> {
        let sh = Shell::new()?;
        let plan = |skip: fn(&str) -> Result<bool>| -> Result<Vec<String>> {
            Ok(publish_steps(
                &sh,
                "rwg-accesskit-macos",
                "aarch64-apple-darwin",
                &packages(),
                |name, _| skip(name),
            )?
            .iter()
            .map(ToString::to_string)
            .collect())
        };
        let steps = plan(|_| Ok(false))?;
        assert_eq!(steps.len(), 5);
        for (step, name) in steps.iter().zip(FORKS) {
            assert!(step.contains(&format!("crates/{name}/Cargo.toml")));
        }
        assert!(steps[3].contains("--target aarch64-apple-darwin"));
        assert_eq!(steps[4], "cargo publish --workspace --registry crates-io");
        assert_eq!(plan(|name| Ok(name == FORKS[0]))?, steps[1..]);
        assert_eq!(plan(|name| Ok(name != FORKS[3]))?, steps[3..4]);
        assert!(plan(|_| Ok(true))?.is_empty());
        assert_eq!(
            plan(|name| Ok(name.starts_with("rwg-")))?,
            [
                "cargo publish --workspace --registry crates-io --exclude rwg-geom --exclude rwg-layout"
            ]
        );
        assert!(plan(|_| Err("index unavailable".into())).is_err());
        Ok(())
    }

    #[test]
    fn rate_limit_delay_respects_registry_time_and_ignores_other_errors() {
        let now = httpdate::parse_http_date("Tue, 15 Dec 2026 10:00:00 GMT").unwrap();
        let detail = "You have published too many new crates in a short period of time. \
            Please try again after Tue, 15 Dec 2026 10:02:30 GMT and see \
            https://crates.io/docs/rate-limits for more details.";
        assert_eq!(retry_delay(detail, now), Some(Duration::from_secs(155)));
        assert_eq!(
            retry_delay(detail, now + Duration::from_secs(300)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            retry_delay("HTTP 429\nRetry-After: 30", now),
            Some(Duration::from_secs(35))
        );
        assert_eq!(
            retry_delay(
                "HTTP/2 429\nretry-after: Tue, 15 Dec 2026 10:01:00 GMT",
                now
            ),
            Some(Duration::from_secs(65))
        );
        assert_eq!(
            retry_delay("429 Too Many Requests", now),
            Some(Duration::from_secs(605))
        );
        assert_eq!(
            retry_delay("warning: HTTP 429\nerror: 403 Forbidden", now),
            None
        );
        assert_eq!(retry_delay("error: version already exists", now), None);
    }

    #[test]
    fn retry_replans_after_fork_and_partial_workspace_uploads() -> Result<()> {
        let sh = Shell::new()?;
        let mut attempt = 0;
        let mut commands = Vec::new();
        let mut waits = Vec::new();
        publish_with_retry(
            || {
                attempt += 1;
                publish_steps(
                    &sh,
                    "rwg-accesskit-macos",
                    "aarch64-apple-darwin",
                    &packages(),
                    |name, version| {
                        assert_eq!(version, "0.1.0");
                        Ok(match attempt {
                            1 => false,
                            2 => name == FORKS[0],
                            3 => FORKS.contains(&name) || name == "rwg-geom",
                            _ => panic!("unexpected retry"),
                        })
                    },
                )
            },
            |cmd| {
                commands.push(cmd.to_string());
                Ok(matches!(commands.len(), 2 | 6).then_some(Duration::from_secs(45)))
            },
            |wait| waits.push(wait),
        )?;
        assert_eq!(waits, [Duration::from_secs(45); 2]);
        assert_eq!(commands.len(), 7);
        assert!(commands[0].contains(FORKS[0]));
        assert!(commands[1].contains(FORKS[1]));
        assert_eq!(commands[1], commands[2]);
        assert_eq!(
            commands[5],
            "cargo publish --workspace --registry crates-io"
        );
        assert_eq!(commands[6], format!("{} --exclude rwg-geom", commands[5]));
        Ok(())
    }

    #[test]
    fn other_failures_stop_without_waiting() -> Result<()> {
        let sh = Shell::new()?;
        let result = publish_with_retry(
            || Ok(vec![cmd!(sh, "cargo publish")]),
            |_| Err("checkout changed".into()),
            |_| panic!("unexpected sleep"),
        );
        assert_eq!(result.unwrap_err().to_string(), "checkout changed");
        Ok(())
    }
}
