use rwg_rquickjs::object::Property;
use rwg_rquickjs::{Array, ArrayBuffer, Ctx, Object, Result, Value as JsValue};
use rwg_value::Value;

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
