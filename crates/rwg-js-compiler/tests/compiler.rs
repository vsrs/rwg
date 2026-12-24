use rwg_js_compiler::{Compiler, DebugInfo, Mode};
use rwg_rquickjs::{CatchResultExt, Context, Module, Runtime};
use rwg_value::bytecode::{Kind, decode};

#[test]
fn script_compilation_does_not_execute_and_preserves_global_semantics() {
    let compiler = Compiler::new().unwrap();
    let bytes = compiler.compile("startup.js", "if(!globalThis.hostReady) throw Error('ran during compilation'); const local=40; result=local+2; function greet(name) { return 'Hello '+name; }", Mode::Script).unwrap();
    let payload = decode(&bytes, Kind::Script, rwg_rquickjs::version()).unwrap();
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        ctx.eval::<(), _>("globalThis.hostReady=true;").unwrap();
        unsafe { ctx.eval_script_bytecode::<()>(payload) }
            .catch(&ctx)
            .unwrap();
        assert_eq!(ctx.eval::<i32, _>("result+local").unwrap(), 82);
        assert_eq!(ctx.eval::<String, _>("greet('JS')").unwrap(), "Hello JS");
        assert!(
            !ctx.eval::<String, _>("greet.toString()")
                .unwrap()
                .contains("return 'Hello '")
        );
    });
}

#[test]
fn bytecode_debug_info_controls_sources_and_locations() {
    assert_eq!(DebugInfo::default(), DebugInfo::Lines);
    for info in [DebugInfo::None, DebugInfo::Lines, DebugInfo::Full] {
        let compiler = Compiler::new().unwrap().debug_info(info);
        check_debug_info(&compiler, info);
    }
}

fn check_debug_info(compiler: &Compiler, info: DebugInfo) {
    let marker = "UNIQUE_COMMENT_IN_NESTED_FUNCTION";
    let source = r#"function outer() {
  function inner() { /* UNIQUE_COMMENT_IN_NESTED_FUNCTION */
    return new Error().stack;
  }
  return inner();
}
globalThis.trace = outer();
globalThis.body = outer.toString();"#;
    assert!(source.contains(marker));
    for (mode, kind) in [(Mode::Script, Kind::Script), (Mode::Module, Kind::Module)] {
        let name = "build/unique-trace.js";
        let bytes = compiler.compile(name, source, mode).unwrap();
        let contains = |s: &str| bytes.windows(s.len()).any(|w| w == s.as_bytes());
        assert_eq!(
            contains(marker),
            info == DebugInfo::Full,
            "{mode:?} {info:?}"
        );
        assert_eq!(contains(name), info != DebugInfo::None, "{mode:?} {info:?}");
        let payload = decode(&bytes, kind, rwg_rquickjs::version()).unwrap();
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            // SAFETY: the matching compiler just produced this trusted artifact.
            match mode {
                Mode::Script => unsafe { ctx.eval_script_bytecode::<()>(payload) }.unwrap(),
                Mode::Module => {
                    let module =
                        unsafe { Module::load_unresolved(ctx.clone(), "app:///trace.js", payload) }
                            .unwrap();
                    module.resolve().unwrap();
                    let (_, promise) = module.eval().unwrap();
                    promise.finish::<()>().unwrap();
                }
            }
            let trace: String = ctx.globals().get("trace").unwrap();
            assert_eq!(
                trace.contains("trace.js:3"),
                info != DebugInfo::None,
                "{mode:?} {info:?}: {trace}"
            );
            let body: String = ctx.globals().get("body").unwrap();
            assert_eq!(body.contains(marker), info == DebugInfo::Full);
        });
    }
}

#[test]
fn modules_load_without_io_and_use_the_actual_url_in_a_cycle() {
    let compiler = Compiler::new().unwrap().debug_info(DebugInfo::None);
    let a = compiler.compile("build/a.js", "import {get} from './b.js'; export const value=42; export function answer(){return get();}", Mode::Module).unwrap();
    let b = compiler
        .compile(
            "build/b.js",
            "import {value} from './a.js'; export function get(){return value;}",
            Mode::Module,
        )
        .unwrap();
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    struct Resolver;
    impl rwg_rquickjs::loader::Resolver for Resolver {
        fn resolve<'js>(
            &mut self,
            _: &rwg_rquickjs::Ctx<'js>,
            base: &str,
            name: &str,
            _: Option<rwg_rquickjs::loader::ImportAttributes<'js>>,
        ) -> rwg_rquickjs::Result<String> {
            Ok(format!(
                "{}/{}",
                base.rsplit_once('/').unwrap().0,
                name.trim_start_matches("./")
            ))
        }
    }
    runtime.set_loader(Resolver, rwg_rquickjs::loader::BuiltinLoader::default());
    context.with(|ctx| {
        let a = unsafe {
            Module::load_unresolved(
                ctx.clone(),
                "app:///live/a.js",
                decode(&a, Kind::Module, rwg_rquickjs::version()).unwrap(),
            )
        }
        .catch(&ctx)
        .unwrap();
        // The missing dependency must not invalidate the retained root handle.
        assert!(a.resolve().catch(&ctx).is_err());
        assert_eq!(a.requests().unwrap(), ["./b.js"]);
        let b = unsafe {
            Module::load_unresolved(
                ctx.clone(),
                "app:///live/b.js",
                decode(&b, Kind::Module, rwg_rquickjs::version()).unwrap(),
            )
        }
        .catch(&ctx)
        .unwrap();
        assert_eq!(a.name::<String>().unwrap(), "app:///live/a.js");
        assert_eq!(a.requests().unwrap(), ["./b.js"]);
        assert_eq!(b.requests().unwrap(), ["./a.js"]);
        a.resolve().unwrap();
        let (a, promise) = a.eval().unwrap();
        promise.finish::<()>().unwrap();
        let answer: rwg_rquickjs::Function = a.namespace().unwrap().get("answer").unwrap();
        assert_eq!(answer.call::<_, i32>(()).unwrap(), 42);
    });
}

#[test]
fn jsx_and_static_policy_use_the_native_parser() {
    let compiler = Compiler::new().unwrap();
    compiler
        .compile(
            "jsx.js",
            "export const ui=()=> <section>hello</section>;",
            Mode::Module,
        )
        .unwrap();
    for (mode, source) in [
        (Mode::Module, "await Promise.resolve();"),
        (
            Mode::Script,
            "function unused(){ return import('./x.js'); }",
        ),
        (
            Mode::Module,
            "import value from './x.js' with {type:'json'};",
        ),
    ] {
        assert!(
            compiler
                .compile("bad.js", source, mode)
                .unwrap_err()
                .to_string()
                .contains("bad.js")
        );
    }
    compiler
        .compile(
            "async.js",
            "export async function run(){await Promise.resolve();}",
            Mode::Module,
        )
        .unwrap();
}

#[test]
fn artifacts_are_deterministic_and_check_both_versions_and_kind() {
    let compiler = Compiler::new().unwrap();
    let a = compiler
        .compile("a.js", "globalThis.result=42;", Mode::Script)
        .unwrap();
    let b = compiler
        .compile("a.js", "globalThis.result=42;", Mode::Script)
        .unwrap();
    assert_eq!(a, b);
    assert!(decode(&a, Kind::Module, rwg_rquickjs::version()).is_err());
    assert!(
        decode(&a, Kind::Script, "incompatible-quickjs")
            .unwrap_err()
            .to_string()
            .contains("QuickJS")
    );
    let mut wrong = a.clone();
    let version = rwg_value::bytecode::RWG_VERSION.as_bytes();
    let offset = wrong
        .windows(version.len())
        .position(|v| v == version)
        .unwrap();
    wrong[offset] = b'9';
    assert!(
        decode(&wrong, Kind::Script, rwg_rquickjs::version())
            .unwrap_err()
            .to_string()
            .contains("rwg")
    );
}

#[test]
fn native_readers_reject_the_wrong_value_kind_without_pointer_casts_or_execution() {
    let compiler = Compiler::new().unwrap();
    let script = compiler
        .compile("script.js", "globalThis.executed=true;", Mode::Script)
        .unwrap();
    let module = compiler
        .compile(
            "module.js",
            "globalThis.executed=true; export const value=42;",
            Mode::Module,
        )
        .unwrap();
    let script = decode(&script, Kind::Script, rwg_rquickjs::version()).unwrap();
    let module = decode(&module, Kind::Module, rwg_rquickjs::version()).unwrap();
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        assert!(
            unsafe { Module::load_unresolved(ctx.clone(), "wrong.js", script) }
                .catch(&ctx)
                .is_err()
        );
        assert!(
            unsafe { ctx.eval_script_bytecode::<()>(module) }
                .catch(&ctx)
                .is_err()
        );
        assert!(
            ctx.eval::<bool, _>("typeof executed==='undefined'")
                .unwrap()
        );
        assert_eq!(ctx.eval::<i32, _>("40+2").unwrap(), 42);
    });
}
