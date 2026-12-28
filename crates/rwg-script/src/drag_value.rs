use rwg_rquickjs::object::Property;
use rwg_rquickjs::{Array, ArrayBuffer, Ctx, Object, Result, Value as JsValue};
use rwg_value::Value;

/// Bound the recursion for cyclic or deeply nested script objects. Copy
/// binary buffers before leaving QuickJS, including nested local payloads.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn source_value(value: JsValue, depth: usize) -> Result<Value> {
    use rwg_rquickjs::TypedArray;
    if depth >= 64 {
        return Err(rwg_rquickjs::Error::new_from_js(
            "cyclic or deep object",
            "drag data",
        ));
    }
    if let Some(array) = value.as_array() {
        return array
            .iter::<JsValue>()
            .map(|v| source_value(v?, depth + 1))
            .collect::<Result<_>>()
            .map(Value::Array);
    }
    if let Some(obj) = value.as_object()
        && !value.is_function()
        && !obj.is_array_buffer()
        && !obj.is_typed_array::<u8>()
    {
        let mut entries = Vec::new();
        for pair in obj.props::<String, JsValue>() {
            let (key, v) = pair?;
            entries.push((Value::string(key), source_value(v, depth + 1)?));
        }
        return Ok(Value::Map(entries));
    }
    if let Ok(array) = TypedArray::<u8>::from_value(value.clone()) {
        // SAFETY: no JS runs between borrowing and copying the backing store.
        let bytes = unsafe { array.as_bytes() }
            .ok_or_else(|| rwg_rquickjs::Error::new_from_js("detached Uint8Array", "drag data"))?;
        return Ok(Value::bytes(bytes));
    }
    if let Some(buffer) = ArrayBuffer::from_value(value.clone()) {
        let raw = buffer
            .as_raw()
            .ok_or_else(|| rwg_rquickjs::Error::new_from_js("detached ArrayBuffer", "drag data"))?;
        // SAFETY: the live buffer is copied without calling into JS.
        return Ok(Value::bytes(unsafe { raw.as_ref() }));
    }
    if value.is_function() {
        return Err(rwg_rquickjs::Error::new_from_js("function", "drag data"));
    }
    Ok(crate::globals::js_to_value(&value))
}

/// Unlike JSON event properties, native payloads can contain real bytes.
pub(crate) fn transfer_value<'js>(ctx: &Ctx<'js>, value: &Value) -> Result<JsValue<'js>> {
    match value {
        Value::Bytes(bytes) => {
            Ok(ArrayBuffer::new_copy(ctx.clone(), bytes.as_slice())?.into_value())
        }
        Value::Array(values) => {
            let array = Array::new(ctx.clone())?;
            for (i, value) in values.iter().enumerate() {
                array.set(i, transfer_value(ctx, value)?)?;
            }
            Ok(array.into_value())
        }
        Value::Map(values) => {
            let object = Object::new(ctx.clone())?;
            for (key, value) in values {
                let key = key
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| key.to_json());
                object.prop(
                    key,
                    Property::from(transfer_value(ctx, value)?)
                        .enumerable()
                        .writable()
                        .configurable(),
                )?;
            }
            Ok(object.into_value())
        }
        Value::Undefined => Ok(JsValue::new_undefined(ctx.clone())),
        _ => ctx.json_parse(crate::globals::value_to_json(value)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_rquickjs::{Context, Runtime};

    #[test]
    fn nested_bytes_and_proto_named_data_remain_ordinary_properties() {
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            let value=Value::Map(vec![
                ("__proto__".into(),Value::Map(vec![("marker".into(),true.into())])),
                ("items".into(),Value::Array(vec![Value::bytes(vec![0,255,42])])),
            ]);
            ctx.globals().set("offer",transfer_value(&ctx,&value).unwrap()).unwrap();
            assert!(ctx.eval::<bool,_>("Object.getPrototypeOf(offer) === Object.prototype && Object.prototype.hasOwnProperty.call(offer, '__proto__') && offer.__proto__.marker").unwrap());
            assert_eq!(ctx.eval::<String,_>("Array.from(new Uint8Array(offer.items[0])).join(',')").unwrap(),"0,255,42");
        });
    }
}
