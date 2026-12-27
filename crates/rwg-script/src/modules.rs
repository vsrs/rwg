//! Native module compilation and linking; no I/O under a QuickJS call (ADR-0319).
use super::*;
use rwg_rquickjs::{
    Module,
    loader::{ImportAttributes, Loader, Resolver},
    module::Declared,
};
use rwg_value::names::ident;

#[derive(Default)]
pub(super) struct Modules {
    compiled: HashMap<String, Persistent<Module<'static, Declared>>>,
    bases: Rc<RefCell<HashMap<String, String>>>,
}

struct ModuleResolver<H> {
    host: Rc<RefCell<H>>,
    bases: Rc<RefCell<HashMap<String, String>>>,
}

impl<H: BindingHost> Resolver for ModuleResolver<H> {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rwg_rquickjs::Result<String> {
        let bases = self.bases.borrow();
        let base = bases.get(base).map(String::as_str).unwrap_or(base);
        #[cfg(feature = "native-modules")]
        if crate::native::registration(name)
            .map_err(|message| rwg_rquickjs::Error::new_resolving_message(base, name, message))?
            .is_some()
        {
            return Ok(name.to_owned());
        }
        self.host
            .borrow()
            .resolve_module(base, name)
            .map_err(|message| rwg_rquickjs::Error::new_resolving_message(base, name, message))
    }
}

struct PreparedModuleLoader;
impl Loader for PreparedModuleLoader {
    fn load<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rwg_rquickjs::Result<Module<'js>> {
        #[cfg(feature = "native-modules")]
        if let Some(module) = crate::native::registration(name)
            .map_err(|message| rwg_rquickjs::Error::new_loading_message(name, message))?
        {
            return (module.declare)(_ctx.clone(), name);
        }
        Err(rwg_rquickjs::Error::new_loading_message(
            name,
            "module was not prepared by the resource loader",
        ))
    }
}

impl<H: BindingHost + 'static> ScriptEngine<H> {
    /// Compile without execution and return canonical dependency URLs.
    /// Inline modules have a unique name but use the document URL as their base.
    pub fn compile_module(
        &self,
        name: &str,
        source: &str,
        base: &str,
    ) -> ScriptResult<Vec<String>> {
        self.prepare_module(name, base, |ctx| {
            Module::declare_unresolved(ctx, name, source)
        })
    }

    /// Read a trusted, versioned module without resolving its resource graph.
    pub fn compile_module_bytecode(
        &self,
        name: &str,
        bytes: &[u8],
        base: &str,
    ) -> ScriptResult<Vec<String>> {
        let payload = rwg_value::bytecode::decode(
            bytes,
            rwg_value::bytecode::Kind::Module,
            rwg_rquickjs::version(),
        )
        .map_err(|e| ScriptError::Compile(e.to_string()))?;
        self.prepare_module(name, base, |ctx| unsafe {
            Module::load_unresolved(ctx, name, payload)
        })
    }

    fn prepare_module(
        &self,
        name: &str,
        base: &str,
        declare: impl for<'js> FnOnce(Ctx<'js>) -> rwg_rquickjs::Result<Module<'js>>,
    ) -> ScriptResult<Vec<String>> {
        let mut slot = self.modules.borrow_mut();
        let modules = slot.get_or_insert_with(|| {
            let modules = Modules::default();
            self.rt.set_loader(
                ModuleResolver {
                    host: self.host.clone(),
                    bases: modules.bases.clone(),
                },
                PreparedModuleLoader,
            );
            modules
        });
        self.ctx.with(|ctx| {
            let result = (|| -> rwg_rquickjs::Result<_> {
                let module = declare(ctx.clone())?;
                let requests = module.requests()?;
                module.meta()?.set(ident::URL, base)?;
                let dependencies = requests
                    .iter()
                    .map(|request| {
                        #[cfg(feature = "native-modules")]
                        if crate::native::registration(request)
                            .map_err(|message| {
                                rwg_rquickjs::Error::new_resolving_message(base, request, message)
                            })?
                            .is_some()
                        {
                            return Ok(None);
                        }
                        self.host
                            .borrow()
                            .resolve_module(base, request)
                            .map(Some)
                            .map_err(|message| {
                                rwg_rquickjs::Error::new_resolving_message(base, request, message)
                            })
                    })
                    .collect::<rwg_rquickjs::Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                if name != base {
                    modules
                        .bases
                        .borrow_mut()
                        .insert(name.to_string(), base.to_string());
                }
                modules
                    .compiled
                    .insert(name.to_string(), Persistent::save(&ctx, module));
                Ok(dependencies)
            })();
            result.catch(&ctx).map_err(|e| ScriptError::Exception {
                message: e.to_string(),
            })
        })
    }

    /// Link a prepared graph and execute its root. Static-only policy rejects
    /// top-level await, so evaluation settles without waiting for external jobs.
    pub fn evaluate_module(&self, name: &str) -> ScriptResult<()> {
        self.evaluate_root(name, false)
    }

    /// Evaluate a `<script type="module" component>` root. After success, expose
    /// named Element subclass exports on globalThis for HTML tag resolution.
    /// Re-exports use their public names. Imports and default exports stay local.
    /// Conflicting globals prevent registration of the entire group.
    pub fn evaluate_component_module(&self, name: &str) -> ScriptResult<()> {
        self.evaluate_root(name, true)
    }

    fn evaluate_root(&self, name: &str, component: bool) -> ScriptResult<()> {
        self.ctx.with(|ctx| {
            let result = (|| -> rwg_rquickjs::Result<()> {
                let module = self
                    .modules
                    .borrow()
                    .as_ref()
                    .and_then(|m| m.compiled.get(name))
                    .cloned()
                    .ok_or_else(|| rwg_rquickjs::Error::new_loading(name))?
                    .restore(&ctx)?;
                module.resolve()?;
                let (evaluated, promise) = module.eval()?;
                promise
                    .result::<()>()
                    .ok_or(rwg_rquickjs::Error::WouldBlock)??;
                if component {
                    let register: Function = ctx.globals().get("__rwgRegisterModuleComponents")?;
                    register.call::<_, ()>((evaluated.namespace()?,))?;
                }
                Ok(())
            })();
            result.catch(&ctx).map_err(|e| ScriptError::Exception {
                message: e.to_string(),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_quickjs_contexts_keep_dynamic_import_and_top_level_await() {
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            Module::declare(ctx.clone(), "dependency", "export const value=42;").unwrap();
            Module::evaluate(
                ctx.clone(),
                "entry",
                "const dependency=await import('dependency'); globalThis.result=dependency.value;",
            )
            .unwrap()
            .finish::<()>()
            .unwrap();
            assert_eq!(ctx.eval::<i32, _>("result").unwrap(), 42);
        });
    }

    #[test]
    fn failed_resolution_preserves_handles_and_can_be_retried_after_preparation() {
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let root = Module::declare_unresolved(
                ctx.clone(),
                "root",
                "import {value} from 'missing'; globalThis.result=value;",
            )
            .unwrap();
            let unrelated =
                Module::declare_unresolved(ctx.clone(), "other", "export const other=1;").unwrap();
            assert!(root.resolve().catch(&ctx).is_err());
            assert_eq!(root.requests().unwrap(), ["missing"]);
            assert!(unrelated.requests().unwrap().is_empty());
            Module::declare_unresolved(ctx.clone(), "missing", "export const value=42;").unwrap();
            root.resolve().unwrap();
            root.eval().unwrap().1.finish::<()>().unwrap();
            assert_eq!(ctx.eval::<i32, _>("result").unwrap(), 42);
            unrelated.resolve().unwrap();
            unrelated.eval().unwrap().1.finish::<()>().unwrap();
        });
    }
}
