use super::*;
use rwg_rquickjs::qjs;
use std::{ffi::CString, time::Instant};

#[test]
fn builtin_debug_policy_is_independent_of_application_bytecode() {
    let builtin = include_bytes!(concat!(env!("OUT_DIR"), "/kbd.js.qbc"));
    let app = rwg_js_macros::include_js_bytecode!("src/kbd.js", script);
    let has_location = |bytes: &[u8]| bytes.windows(6).any(|s| s == b"kbd.js");
    assert_eq!(
        has_location(builtin),
        !cfg!(feature = "script-js-debug-none")
    );
    assert!(has_location(app));
}

#[test]
fn bytecode_macro_is_usable_without_the_engine_or_resource_facade() {
    const CODE: &[u8] = rwg_js_macros::include_js_bytecode!("src/kbd.js", script);
    const SOURCE: &str = rwg_js_macros::include_js_source!("src/kbd.js", script);
    assert_eq!(SOURCE, KBD);
    let runtime = Runtime::new().unwrap();
    let context = Context::full(&runtime).unwrap();
    context.with(|ctx| {
        eval_compiled(&ctx, CODE).unwrap();
        assert_eq!(ctx.eval::<String, _>("kbd.Key.Enter").unwrap(), "Enter");
    });
}

#[test]
#[ignore = "manual isolated startup phase measurements"]
fn source_and_bytecode_startup_phases() {
    for binary in [false, true] {
        let mut samples = Vec::new();
        for iteration in 0..22 {
            let start = Instant::now();
            let runtime = Runtime::new().unwrap();
            let context = Context::full(&runtime).unwrap();
            let create = start.elapsed();
            let host = Rc::new(RefCell::new(MockHost::default()));
            let mut phases = [create.as_nanos(), 0, 0, 0];
            context.with(|ctx| {
                let start = Instant::now();
                install_globals(
                    &ctx,
                    &host,
                    &Rc::default(),
                    &Rc::new(Cell::new(1)),
                    &Diagnostics::default(),
                )
                .unwrap();
                ctx.globals()
                    .set(
                        "__rwg_callHost",
                        Function::new(ctx.clone(), || "=".to_string()).unwrap(),
                    )
                    .unwrap();
                phases[1] = start.elapsed().as_nanos();
                for (name, source, artifact) in [
                    (
                        "prelude.js",
                        PRELUDE,
                        include_bytes!(concat!(env!("OUT_DIR"), "/prelude.js.qbc")).as_slice(),
                    ),
                    (
                        "kbd.js",
                        KBD,
                        include_bytes!(concat!(env!("OUT_DIR"), "/kbd.js.qbc")).as_slice(),
                    ),
                    #[cfg(feature = "system-dialogs")]
                    (
                        "system_dialogs.js",
                        include_str!("../system_dialogs.js"),
                        include_bytes!(concat!(env!("OUT_DIR"), "/system_dialogs.js.qbc"))
                            .as_slice(),
                    ),
                ] {
                    let source = CString::new(source).unwrap();
                    let name = CString::new(name).unwrap();
                    let pointer = ctx.as_raw().as_ptr();
                    let start = Instant::now();
                    let code = if binary {
                        let payload = rwg_value::bytecode::decode(
                            artifact,
                            rwg_value::bytecode::Kind::Script,
                            rwg_rquickjs::version(),
                        )
                        .unwrap();
                        unsafe {
                            qjs::JS_ReadObject(
                                pointer,
                                payload.as_ptr(),
                                payload.len() as _,
                                qjs::JS_READ_OBJ_BYTECODE as i32,
                            )
                        }
                    } else {
                        unsafe {
                            qjs::JS_Eval(
                                pointer,
                                source.as_ptr(),
                                source.as_bytes().len() as _,
                                name.as_ptr(),
                                (qjs::JS_EVAL_TYPE_GLOBAL
                                    | qjs::JS_EVAL_FLAG_STRICT
                                    | qjs::JS_EVAL_FLAG_COMPILE_ONLY)
                                    as i32,
                            )
                        }
                    };
                    phases[2] += start.elapsed().as_nanos();
                    assert!(!unsafe { qjs::JS_IsException(code) });
                    let start = Instant::now();
                    let value = unsafe { qjs::JS_EvalFunction(pointer, code) };
                    phases[3] += start.elapsed().as_nanos();
                    assert!(!unsafe { qjs::JS_IsException(value) });
                    unsafe { qjs::JS_FreeValue(pointer, value) };
                }
                assert_eq!(
                    ctx.eval::<String, _>("typeof Element+':'+kbd.Key.Enter")
                        .unwrap(),
                    "function:Enter"
                );
            });
            if iteration > 0 {
                samples.push(phases);
            }
        }
        let medians: Vec<_> = (0..4)
            .map(|phase| {
                let mut times: Vec<_> = samples.iter().map(|s| s[phase]).collect();
                times.sort_unstable();
                times[times.len() / 2]
            })
            .collect();
        println!(
            "startup binary={binary} create_ns={} bindings_ns={} prepare_ns={} execute_ns={}",
            medians[0], medians[1], medians[2], medians[3]
        );
    }
}
