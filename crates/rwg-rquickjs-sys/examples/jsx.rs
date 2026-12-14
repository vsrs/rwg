use std::ffi::{CStr, CString};

use rwg_rquickjs_sys::{
    JS_Eval, JS_FreeCString, JS_FreeContext, JS_FreeRuntime, JS_FreeValue, JS_GetException,
    JS_IsException, JS_NewContext, JS_NewRuntime, JS_ToCString, JS_EVAL_TYPE_GLOBAL,
};

fn main() {
    let source = CString::new(
        r#"
        globalThis.__rwg_jsx = (tag, attributes, children) => ({ tag, attributes, children });
        const Panel = "Panel";
        const Item = "Item";
        const defaults = { role: "region" };
        const ready = true;
        JSON.stringify(<Panel {...defaults} active title={"Native JSX"}>{ready && <Item id="one"/>}<span>ready</span></Panel>);
        "#,
    )
    .expect("JavaScript source must not contain NUL");
    let filename = CString::new("jsx-example.js").unwrap();

    unsafe {
        let runtime = JS_NewRuntime();
        assert!(!runtime.is_null(), "QuickJS runtime allocation failed");
        let context = JS_NewContext(runtime);
        assert!(!context.is_null(), "QuickJS context allocation failed");

        let value = JS_Eval(
            context,
            source.as_ptr(),
            source.as_bytes().len() as _,
            filename.as_ptr(),
            JS_EVAL_TYPE_GLOBAL as i32,
        );
        if JS_IsException(value) {
            let exception = JS_GetException(context);
            let error = JS_ToCString(context, exception);
            if !error.is_null() {
                eprintln!(
                    "JSX evaluation failed: {}",
                    CStr::from_ptr(error).to_string_lossy()
                );
                JS_FreeCString(context, error);
            }
            JS_FreeValue(context, exception);
            JS_FreeContext(context);
            JS_FreeRuntime(runtime);
            std::process::exit(1);
        }

        let text = JS_ToCString(context, value);
        assert!(!text.is_null(), "result was not convertible to a string");
        println!("{}", CStr::from_ptr(text).to_string_lossy());

        JS_FreeCString(context, text);
        JS_FreeValue(context, value);
        JS_FreeContext(context);
        JS_FreeRuntime(runtime);
    }
}
