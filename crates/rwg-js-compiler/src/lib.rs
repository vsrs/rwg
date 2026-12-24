//! Build-time JavaScript/JSX compilation, without executing application code.
//! Uses rwg's native JSX parser. Artifacts carry rwg and QuickJS versions.

use rwg_rquickjs::{CatchResultExt, Context, Module, Runtime, WriteOptions};
use rwg_value::bytecode::{self, Kind};
use std::path::Path;
mod assets;
pub use assets::{Assets, PreparedAssets};

/// Native compiler version used in executable resource headers.
pub fn quickjs_version() -> &'static str {
    rwg_rquickjs::version()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Script,
    Module,
}

/// Information retained in precompiled scripts and modules.
/// All modes retain executable data such as literals and import specifiers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugInfo {
    /// Omit function source, build filenames and line/column mappings.
    None,
    /// Keep locations for stack traces, without function source.
    #[default]
    Lines,
    /// Also keep original function bodies for Function.prototype.toString.
    Full,
}

#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Error {}

/// One build-side VM reused for a group of compilation jobs.
pub struct Compiler {
    context: Context,
    _runtime: Runtime,
    debug_info: DebugInfo,
}
impl Compiler {
    pub fn new() -> Result<Self, Error> {
        let runtime = Runtime::new().map_err(|e| Error(e.to_string()))?;
        let context = Context::full(&runtime).map_err(|e| Error(e.to_string()))?;
        context.with(|ctx| ctx.set_static_modules_only(true));
        Ok(Self {
            context,
            _runtime: runtime,
            debug_info: DebugInfo::default(),
        })
    }

    /// Choose how much debug information is included in subsequent artifacts.
    pub fn debug_info(mut self, info: DebugInfo) -> Self {
        self.debug_info = info;
        self
    }

    /// Compile without evaluating code or resolving module dependencies.
    /// Defaults to [DebugInfo::Lines] for both scripts and modules.
    pub fn compile(&self, name: &str, source: &str, mode: Mode) -> Result<Vec<u8>, Error> {
        self.context.with(|ctx| {
            let result = (|| -> rwg_rquickjs::Result<_> {
                let options = WriteOptions {
                    strip_source: self.debug_info != DebugInfo::Full,
                    strip_debug: self.debug_info == DebugInfo::None,
                    ..Default::default()
                };
                let (payload, kind) = match mode {
                    Mode::Script => (
                        ctx.compile_script_with_options(name, source, options)?,
                        Kind::Script,
                    ),
                    Mode::Module => {
                        // QuickJS serializes the module name separately from debug
                        // data. The loader assigns the runtime URL before linking.
                        let module_name = if options.strip_debug { "" } else { name };
                        let module = Module::declare_unresolved(ctx.clone(), module_name, source)?;
                        module.requests()?;
                        (module.write(options)?, Kind::Module)
                    }
                };
                Ok(bytecode::encode(&payload, kind, rwg_rquickjs::version()))
            })();
            result
                .catch(&ctx)
                .map_err(|e| Error(format!("{name}: {e}")))
        })
    }

    pub fn compile_file(&self, path: impl AsRef<Path>, mode: Mode) -> Result<Vec<u8>, Error> {
        let path = path.as_ref();
        let source =
            std::fs::read_to_string(path).map_err(|e| Error(format!("{}: {e}", path.display())))?;
        self.compile(&path.to_string_lossy(), &source, mode)
    }

    pub fn compile_to_file(
        &self,
        path: impl AsRef<Path>,
        output: impl AsRef<Path>,
        mode: Mode,
    ) -> Result<(), Error> {
        let bytes = self.compile_file(path, mode)?;
        std::fs::write(output.as_ref(), bytes)
            .map_err(|e| Error(format!("{}: {e}", output.as_ref().display())))
    }
}
