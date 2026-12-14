//! Bounded plain-data conversion shared by optional native source bridges.

use super::*;
use rwg_value::names::ident;

pub(super) fn install<H: BindingHost + 'static>(
    ctx: &Ctx<'_>,
    host: &Rc<RefCell<H>>,
    diagnostics: &Diagnostics,
    global: &str,
    target: &'static str,
    command: impl Fn(&mut H, u64, &str, &str, Value) -> Result<Value, String> + 'static,
) -> ScriptResult<()> {
    let host = host.clone();
    let diagnostics = diagnostics.clone();
    let f = Function::new(
        ctx.clone(),
        move |node: f64, token: String, op: String, data: JsValue| -> String {
            if !matches!(op.as_str(), ident::BIND | ident::REPORT | ident::MANAGED)
                && matches!(
                    command(
                        &mut *host.borrow_mut(),
                        node as u64,
                        &token,
                        ident::ALIVE,
                        Value::Null
                    ),
                    Ok(Value::Bool(false))
                )
            {
                return "=false".into();
            }
            let result = bounded_value(&data, 0, &mut 262_144, &mut (16 << 20))
                .and_then(|v| command(&mut *host.borrow_mut(), node as u64, &token, &op, v));
            match result {
                Ok(v) => format!("={}", v.to_json()),
                Err(message) => {
                    diagnostics.emit(Diagnostic::new(DiagnosticLevel::Error, target, &message));
                    format!("!{message}")
                }
            }
        },
    )
    .map_err(qerr)?;
    ctx.globals().set(global, f).map_err(qerr)
}

pub(super) fn bounded_value(
    v: &JsValue<'_>,
    depth: usize,
    nodes: &mut usize,
    bytes: &mut usize,
) -> Result<Value, String> {
    if depth > 32 || *nodes == 0 || *bytes < 32 {
        return Err(
            "source message exceeds conversion budget (depth 32, 262144 values, 16 MiB)".into(),
        );
    }
    *nodes -= 1;
    *bytes -= 32;
    if let Some(array) = v.as_array() {
        if array.len() > *nodes {
            return Err("source array exceeds conversion budget".into());
        }
        let mut out = Vec::with_capacity(array.len());
        for item in array.iter::<JsValue>() {
            out.push(bounded_value(
                &item.catch(v.ctx()).map_err(|e| e.to_string())?,
                depth + 1,
                nodes,
                bytes,
            )?);
        }
        return Ok(Value::Array(out));
    }
    if let Some(object) = v.as_object().filter(|_| !v.is_function()) {
        let mut out = Vec::new();
        for entry in object.props::<String, JsValue>() {
            let (key, value) = entry.catch(v.ctx()).map_err(|e| e.to_string())?;
            *bytes = bytes
                .checked_sub(key.len())
                .ok_or("source keys exceed conversion budget")?;
            out.push((
                Value::string(key),
                bounded_value(&value, depth + 1, nodes, bytes)?,
            ));
        }
        return Ok(Value::Map(out));
    }
    if v.is_undefined() || v.is_null() || v.is_bool() || v.is_number() || v.is_string() {
        let value = js_to_value(v);
        if let Value::String(s) = &value {
            *bytes = bytes
                .checked_sub(s.len())
                .ok_or("source text exceeds conversion budget")?;
        }
        if matches!(value, Value::Float(f) if !f.is_finite()) {
            return Err("source values must contain finite numbers".into());
        }
        return Ok(value);
    }
    Err("source messages contain only plain data; use decimal strings for u64 IDs".into())
}
