use crate::{Compiler, DebugInfo, Error, Mode};
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
};

const SCRIPT_MIME: &str = "application/x-rwg-quickjs-script";
const MODULE_MIME: &str = "application/x-rwg-quickjs-module";
static NAMES: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Directory preparation for a consuming package's build.rs.
#[derive(Default)]
pub struct Assets {
    root: PathBuf,
    modules: Vec<String>,
    scripts: Vec<String>,
    includes: Vec<String>,
    excludes: Vec<String>,
    bytecode: Option<bool>,
    debug_info: DebugInfo,
}

/// Directory published by a successful preparation call.
pub struct PreparedAssets {
    /// Owned directory containing compiled JS and private .rwg-assets.json.
    /// Original ordinary resources and source-mode JS are never copied here.
    pub directory: PathBuf,
}

impl Assets {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            ..Self::default()
        }
    }
    pub fn modules(mut self, pattern: impl Into<String>) -> Self {
        self.modules.push(pattern.into());
        self
    }
    pub fn scripts(mut self, pattern: impl Into<String>) -> Self {
        self.scripts.push(pattern.into());
        self
    }
    /// Include ordinary resources; repeated patterns are a union, none means all.
    /// Explicitly selected modules/scripts are independent of these filters.
    pub fn include(mut self, pattern: impl Into<String>) -> Self {
        self.includes.push(pattern.into());
        self
    }
    /// Exclude ordinary resources, taking precedence over ordinary includes.
    pub fn exclude(mut self, pattern: impl Into<String>) -> Self {
        self.excludes.push(pattern.into());
        self
    }
    pub fn bytecode(mut self, enabled: bool) -> Self {
        self.bytecode = Some(enabled);
        self
    }

    /// Set the debug information for compiled assets. Source mode is unaffected.
    pub fn debug_info(mut self, info: DebugInfo) -> Self {
        self.debug_info = info;
        self
    }

    /// Publish NAME with the prepared directory to the consuming Rust compilation.
    /// Automatic mode follows the target's debug_assertions configuration.
    /// Use rwg::Embed to merge original resources with this prepared directory.
    pub fn prepare(self, name: &str) -> Result<PreparedAssets, Error> {
        if name.is_empty()
            || !name
                .bytes()
                .enumerate()
                .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit())
        {
            return Err(Error(format!("invalid asset environment name: {name}")));
        }
        let mut names = NAMES.lock().unwrap();
        if names.contains(name) {
            return Err(Error(format!("asset environment name reused: {name}")));
        }
        let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
            .ok_or_else(|| Error("prepare requires Cargo's CARGO_MANIFEST_DIR".into()))?;
        let output = env::var_os("OUT_DIR")
            .ok_or_else(|| Error("prepare requires Cargo's OUT_DIR".into()))?;
        let root = Path::new(&manifest_dir).join(&self.root);
        let prepared = self.prepare_at(
            &root,
            Path::new(&output),
            name,
            env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some(),
        )?;
        println!("cargo::rustc-env={name}={}", prepared.directory.display());
        names.insert(name.into());
        Ok(prepared)
    }

    fn prepare_at(
        &self,
        root: &Path,
        out: &Path,
        name: &str,
        debug: bool,
    ) -> Result<PreparedAssets, Error> {
        let root = root.canonicalize().map_err(io)?;
        let modules = patterns(&self.modules)?;
        let scripts = patterns(&self.scripts)?;
        // Validate even in source mode; the derive applies ordinary filters.
        patterns(&self.includes)?;
        patterns(&self.excludes)?;
        let compile = self.bytecode.unwrap_or(!debug);
        let output = out.join("rwg-assets").join(name);
        fs::create_dir_all(&output).map_err(io)?;
        let output = output.canonicalize().map_err(io)?;
        if !output.starts_with(out.canonicalize().map_err(io)?) {
            return Err(Error("asset output escapes OUT_DIR".into()));
        }
        if output.starts_with(&root) {
            return Err(Error(
                "asset input must not contain its generated output directory".into(),
            ));
        }
        let entries = walkdir::WalkDir::new(&root).sort_by_file_name();
        let mut compiler = None;
        let mut present = HashSet::new();
        let mut table = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| Error(e.to_string()))?;
            println!("cargo::rerun-if-changed={}", entry.path().display());
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry.path().strip_prefix(&root).unwrap();
            let logical = relative
                .to_str()
                .ok_or_else(|| Error("asset path is not UTF-8".into()))?
                .replace('\\', "/");
            if logical == ".rwg-assets.json" {
                return Err(Error(
                    ".rwg-assets.json is reserved for generated metadata".into(),
                ));
            }
            let module = modules.is_match(&logical);
            let script = scripts.is_match(&logical);
            if module && script {
                return Err(Error(format!(
                    "{logical}: selected as both script and module"
                )));
            }
            if !compile || !(module || script) {
                continue;
            }
            let compiler = match &compiler {
                Some(c) => c,
                None => {
                    compiler = Some(Compiler::new()?.debug_info(self.debug_info));
                    compiler.as_ref().unwrap()
                }
            };
            let source = fs::read_to_string(entry.path()).map_err(io)?;
            let mode = if module { Mode::Module } else { Mode::Script };
            table.push((
                logical.clone(),
                if module { MODULE_MIME } else { SCRIPT_MIME },
            ));
            let bytes = compiler.compile(&logical, &source, mode)?;
            let target = output.join(relative);
            fs::create_dir_all(target.parent().unwrap()).map_err(io)?;
            write_changed(&target, &bytes)?;
            present.insert(target);
        }
        table.sort_unstable();
        let metadata = serde_json::json!({
            "version": 1,
            "source": root.to_str().ok_or_else(|| Error("asset root is not UTF-8".into()))?,
            "modules": self.modules,
            "scripts": self.scripts,
            "includes": self.includes,
            "excludes": self.excludes,
            "bytecode": compile,
            "artifacts": table,
        });
        let metadata_path = output.join(".rwg-assets.json");
        write_changed(
            &metadata_path,
            serde_json::to_string_pretty(&metadata).unwrap().as_bytes(),
        )?;
        present.insert(metadata_path);
        // Walk without following directory symlinks; delete only files inside
        // the canonical directory owned by this preparation call.
        for entry in walkdir::WalkDir::new(&output) {
            let entry = entry.map_err(|e| Error(e.to_string()))?;
            if entry.file_type().is_file() && !present.contains(entry.path()) {
                fs::remove_file(entry.path()).map_err(io)?;
            }
        }
        Ok(PreparedAssets { directory: output })
    }
}

fn patterns(patterns: &[String]) -> Result<GlobSet, Error> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        builder.add(Glob::new(pattern).map_err(|e| Error(e.to_string()))?);
    }
    builder.build().map_err(|e| Error(e.to_string()))
}
fn io(error: std::io::Error) -> Error {
    Error(error.to_string())
}
fn write_changed(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    if fs::read(path).ok().as_deref() != Some(bytes) {
        fs::write(path, bytes).map_err(io)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_overrides_metadata_and_stale_files() {
        let temp = env::temp_dir().join(format!(
            "rwg-assets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = temp.join("input with space");
        let out = temp.join("output");
        fs::create_dir_all(root.join("modules")).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(
            root.join("modules/a.js"),
            "export function a() { /* original body */ return 42; }",
        )
        .unwrap();
        fs::write(root.join("style.css"), "body{}").unwrap();
        let unicode = "modules/caf\u{e9}.js";
        fs::write(root.join(unicode), "export const label='unicode';").unwrap();
        let builder = Assets::new(&root)
            .modules("modules/**/*.js")
            .include("**/*.css")
            .include("images/**")
            .exclude("**/*.bak");
        let debug = builder.prepare_at(&root, &out, "DEBUG", true).unwrap();
        assert_ne!(debug.directory, root.canonicalize().unwrap());
        assert_eq!(
            walkdir::WalkDir::new(&debug.directory).into_iter().count(),
            2
        );
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(debug.directory.join(".rwg-assets.json")).unwrap())
                .unwrap();
        assert_eq!(metadata["bytecode"], false);
        assert_eq!(
            metadata["includes"],
            serde_json::json!(["**/*.css", "images/**"])
        );
        assert_eq!(metadata["excludes"], serde_json::json!(["**/*.bak"]));
        assert_eq!(
            metadata["source"],
            root.canonicalize().unwrap().to_str().unwrap()
        );
        assert!(!out.join("rwg-assets/DEBUG.rs").exists());
        let release = builder.prepare_at(&root, &out, "RELEASE", false).unwrap();
        assert!(
            fs::read(release.directory.join(unicode))
                .unwrap()
                .starts_with(b"RWGQJBC\0")
        );
        let stamp = fs::metadata(release.directory.join("modules/a.js"))
            .unwrap()
            .modified()
            .unwrap();
        builder.prepare_at(&root, &out, "RELEASE", false).unwrap();
        assert_eq!(
            fs::metadata(release.directory.join("modules/a.js"))
                .unwrap()
                .modified()
                .unwrap(),
            stamp
        );
        assert!(
            fs::read(release.directory.join("modules/a.js"))
                .unwrap()
                .starts_with(b"RWGQJBC\0")
        );
        assert!(!release.directory.join("style.css").exists());
        let compiled = release.directory.join("modules/a.js");
        for info in [DebugInfo::Full, DebugInfo::None, DebugInfo::Lines] {
            Assets::new(&root)
                .modules("modules/**/*.js")
                .bytecode(true)
                .debug_info(info)
                .prepare_at(&root, &out, "RELEASE", true)
                .unwrap();
            let bytes = fs::read(&compiled).unwrap();
            let contains = |s: &str| bytes.windows(s.len()).any(|w| w == s.as_bytes());
            assert_eq!(contains("original body"), info == DebugInfo::Full);
            assert_eq!(contains("modules/a.js"), info != DebugInfo::None);
        }
        assert_eq!(fs::read(root.join("style.css")).unwrap(), b"body{}");
        assert!(
            fs::read_to_string(release.directory.join(".rwg-assets.json"))
                .unwrap()
                .contains("modules/a.js")
        );
        assert!(!out.join("rwg-assets/RELEASE.rs").exists());
        fs::remove_file(root.join("modules/a.js")).unwrap();
        builder.prepare_at(&root, &out, "RELEASE", false).unwrap();
        assert!(!release.directory.join("modules/a.js").exists());
        fs::write(root.join("modules/a.js"), "not valid JS!").unwrap();
        assert!(builder.prepare_at(&root, &out, "RELEASE", false).is_err());
        assert!(
            Assets::new(&root)
                .modules("**/*.js")
                .bytecode(false)
                .prepare_at(&root, &out, "SOURCE", false)
                .is_ok()
        );
        assert!(
            Assets::new(&root)
                .modules("**/*.js")
                .bytecode(true)
                .prepare_at(&root, &out, "FORCED", true)
                .is_err()
        );
        assert!(
            Assets::new(&root)
                .include("[")
                .prepare_at(&root, &out, "BAD", true)
                .is_err()
        );
        assert!(
            Assets::new(&root)
                .exclude("[")
                .prepare_at(&root, &out, "BAD", true)
                .is_err()
        );
        let source = Assets::new(&root)
            .modules("**/*.js")
            .bytecode(false)
            .prepare_at(&root, &out, "RELEASE", false)
            .unwrap();
        assert!(
            !source.directory.join(unicode).exists(),
            "source mode removes stale bytecode"
        );
        fs::write(root.join(".rwg-assets.json"), "{}").unwrap();
        assert!(builder.prepare_at(&root, &out, "RESERVED", true).is_err());
        fs::remove_file(root.join(".rwg-assets.json")).unwrap();
        assert!(matches!(
            Assets::new(&root)
                .modules("**/*.js")
                .scripts("**/*.js")
                .prepare_at(&root, &out, "OVERLAP", true),
            Err(Error(message)) if message.contains("both script and module")
        ));
        let temp = temp.canonicalize().unwrap();
        assert!(temp.starts_with(env::temp_dir().canonicalize().unwrap()));
        assert!(
            temp.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("rwg-assets-")
        );
        fs::remove_dir_all(temp).unwrap();
    }
}
