//! Typed values and link-time registration for Rust-backed ES modules.

use rwg_value::names::ident;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::Arc;

use rwg_geom::{Affine, Edges, Point, Rect, Size};
use rwg_rquickjs::{Array, ArrayBuffer, FromJs as QuickFromJs, IntoJs as QuickIntoJs, TypedArray};
#[doc(hidden)]
pub use rwg_rquickjs::{
    Class, Constructor, Ctx, Error, Function, JsLifetime, Module, Object, Result, Value as JsValue,
    class::{JsClass, Trace, Tracer, Writable},
    function::This,
    module::{Declarations, Declared, Exports, ModuleDef},
    object::Accessor,
};
use rwg_value::{Angle, Bytes, Color, DateTime, Duration, Length, Value};

pub use linkme;

// Each page has its own QuickJS runtime. Only the engine's document key
// crosses the crate boundary. No window handle or application data enters JS.
struct DocumentKey(u32);

// SAFETY: the key contains no JS values, references or lifetime parameters.
unsafe impl<'js> JsLifetime<'js> for DocumentKey {
    type Changed<'to> = Self;
}

impl<H: crate::BindingHost + 'static> crate::ScriptEngine<H> {
    #[doc(hidden)]
    pub fn bind_native_document(&self, id: u32) -> crate::ScriptResult<()> {
        self.ctx.with(|ctx| {
            ctx.store_userdata(DocumentKey(id))
                .map(|_| ())
                .map_err(|_| crate::ScriptError::Native("document context is busy".into()))
        })
    }
}

#[doc(hidden)]
pub fn native_document_id(ctx: &Ctx<'_>) -> Result<u32> {
    ctx.userdata::<DocumentKey>()
        .map(|key| key.0)
        .ok_or_else(|| {
            rwg_rquickjs::Exception::throw_message(ctx, "missing native module document context")
        })
}

/// Convert a JavaScript value to a Rust value used by a native module.
///
/// This trait belongs to rwg so foundational crates remain independent of
/// QuickJS. Applications normally derive it rather than implement it by hand.
pub trait FromJs<'js>: Sized {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self>;
}

/// Convert a native-module result to JavaScript.
pub trait IntoJs<'js> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>>;
}

/// Internal adapter between rwg's bridge traits and rquickjs callbacks.
#[doc(hidden)]
pub struct Bridge<T>(pub T);

impl<'js, T: FromJs<'js>> QuickFromJs<'js> for Bridge<T> {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        T::from_js(ctx, value).map(Self)
    }
}

impl<'js, T: IntoJs<'js>> QuickIntoJs<'js> for Bridge<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        self.0.into_js(ctx)
    }
}

macro_rules! quick_conversions {
    ($($type:ty),* $(,)?) => {$ (
        impl<'js> FromJs<'js> for $type {
            fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
                <$type as QuickFromJs>::from_js(ctx, value)
            }
        }
        impl<'js> IntoJs<'js> for $type {
            fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
                QuickIntoJs::into_js(self, ctx)
            }
        }
    )*};
}

quick_conversions!(
    bool,
    i8,
    u8,
    i16,
    u16,
    i32,
    u32,
    i64,
    u64,
    isize,
    usize,
    f32,
    f64,
    String,
    ()
);

impl<'js, T: FromJs<'js>> FromJs<'js> for Option<T> {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        if value.is_null() || value.is_undefined() {
            Ok(None)
        } else {
            T::from_js(ctx, value).map(Some)
        }
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Option<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        match self {
            Some(value) => value.into_js(ctx),
            None => Ok(JsValue::new_undefined(ctx.clone())),
        }
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for Vec<T> {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        let ty = value.type_name();
        let array = value
            .into_array()
            .ok_or_else(|| rwg_rquickjs::Error::new_from_js(ty, "Array"))?;
        array
            .iter::<JsValue>()
            .map(|value| T::from_js(ctx, value?))
            .collect()
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for Vec<T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        let array = Array::new(ctx.clone())?;
        for (index, value) in self.into_iter().enumerate() {
            array.set(index, value.into_js(ctx)?)?;
        }
        Ok(array.into_value())
    }
}

impl<'js, T: FromJs<'js>> FromJs<'js> for HashMap<String, T> {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        let object = Object::from_value(value)?;
        object
            .props::<String, JsValue>()
            .map(|entry| {
                let (key, value) = entry?;
                Ok((key, T::from_js(ctx, value)?))
            })
            .collect()
    }
}

impl<'js, T: IntoJs<'js>> IntoJs<'js> for HashMap<String, T> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        let object = Object::new(ctx.clone())?;
        for (key, value) in self {
            object.set(key, value.into_js(ctx)?)?;
        }
        Ok(object.into_value())
    }
}

impl<'js, T: IntoJs<'js>, E: Display> IntoJs<'js> for std::result::Result<T, E> {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        match self {
            Ok(value) => value.into_js(ctx),
            // An application error is already a message for the caller.
            Err(error) => Err(rwg_rquickjs::Exception::throw_message(
                ctx,
                &error.to_string(),
            )),
        }
    }
}

fn typed_object<'js>(ctx: &Ctx<'js>, kind: &str) -> Result<Object<'js>> {
    let object = Object::new(ctx.clone())?;
    object.set(ident::RWG_TYPE, kind)?;
    Ok(object)
}

fn object_kind(object: &Object<'_>) -> Option<String> {
    object.get(ident::RWG_TYPE).ok()
}

macro_rules! unit_conversion {
    ($type:ty, $kind:path) => {
        impl<'js> FromJs<'js> for $type {
            fn from_js(_ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
                if let Some(text) = value.as_string() {
                    let text = text.to_string()?;
                    return text.parse().map_err(|error: rwg_value::ParseUnitError| {
                        rwg_rquickjs::Error::new_from_js_message("string", $kind, error.to_string())
                    });
                }
                let object = Object::from_value(value)?;
                let value: f64 = object.get(ident::VALUE)?;
                let unit: String = object.get(ident::UNIT)?;
                format!("{value}{unit}")
                    .parse()
                    .map_err(|error: rwg_value::ParseUnitError| {
                        rwg_rquickjs::Error::new_from_js_message("object", $kind, error.to_string())
                    })
            }
        }

        impl<'js> IntoJs<'js> for $type {
            fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
                let object = typed_object(ctx, $kind)?;
                object.set(ident::VALUE, self.value as f64)?;
                object.set(ident::UNIT, self.unit.suffix())?;
                Ok(object.into_value())
            }
        }
    };
}

unit_conversion!(Length, ident::LENGTH);
unit_conversion!(Duration, ident::DURATION);
unit_conversion!(Angle, ident::ANGLE);

impl<'js> FromJs<'js> for Color {
    fn from_js(_ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        if let Some(text) = value.as_string() {
            let text = text.to_string()?;
            return text.parse().map_err(|error: rwg_value::ParseColorError| {
                rwg_rquickjs::Error::new_from_js_message("string", "Color", error.to_string())
            });
        }
        let object = Object::from_value(value)?;
        Ok(Color::rgba(
            object.get(ident::R)?,
            object.get(ident::G)?,
            object.get(ident::B)?,
            object.get::<_, Option<u8>>(ident::A)?.unwrap_or(255),
        ))
    }
}

impl<'js> IntoJs<'js> for Color {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        let object = typed_object(ctx, ident::COLOR)?;
        object.set(ident::R, self.r)?;
        object.set(ident::G, self.g)?;
        object.set(ident::B, self.b)?;
        object.set(ident::A, self.a)?;
        Ok(object.into_value())
    }
}

impl<'js> FromJs<'js> for DateTime {
    fn from_js(_ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        let object = Object::from_value(value)?;
        Ok(Self {
            ms: object.get(ident::MS)?,
            has_time: object
                .get::<_, Option<bool>>(ident::HAS_TIME)?
                .unwrap_or(true),
            utc: object.get::<_, Option<bool>>(ident::UTC)?.unwrap_or(false),
        })
    }
}

impl<'js> IntoJs<'js> for DateTime {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        let object = typed_object(ctx, ident::DATE)?;
        object.set(ident::MS, self.ms)?;
        object.set(ident::HAS_TIME, self.has_time)?;
        object.set(ident::UTC, self.utc)?;
        Ok(object.into_value())
    }
}

macro_rules! record_conversion {
    ($type:ty { $($field:ident),+ $(,)? }) => {
        impl<'js> FromJs<'js> for $type {
            fn from_js(_ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
                let object = Object::from_value(value)?;
                let result = Self { $($field: object.get(stringify!($field))?,)+ };
                if [$((result.$field as f64).is_finite()),+].into_iter().all(|v| v) {
                    Ok(result)
                } else {
                    Err(rwg_rquickjs::Error::new_from_js_message(
                        "object", stringify!($type), "components must be finite",
                    ))
                }
            }
        }
        impl<'js> IntoJs<'js> for $type {
            fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
                let object = Object::new(ctx.clone())?;
                $(object.set(stringify!($field), self.$field)?;)+
                Ok(object.into_value())
            }
        }
    };
}

record_conversion!(Point { x, y });
record_conversion!(Size { w, h });
record_conversion!(Rect { x, y, w, h });
record_conversion!(Edges {
    top,
    right,
    bottom,
    left
});
record_conversion!(Affine { a, b, c, d, tx, ty });

impl<'js> FromJs<'js> for Bytes {
    fn from_js(_ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        if let Ok(array) = TypedArray::<u8>::from_value(value.clone()) {
            // No JavaScript runs while the backing store is copied.
            let bytes = unsafe { array.as_bytes() }
                .ok_or_else(|| rwg_rquickjs::Error::new_from_js("detached Uint8Array", "Bytes"))?;
            return Ok(Bytes(Arc::from(bytes)));
        }
        let buffer = ArrayBuffer::from_value(value)
            .ok_or_else(|| rwg_rquickjs::Error::new_from_js(ident::VALUE, "Bytes"))?;
        let raw = buffer
            .as_raw()
            .ok_or_else(|| rwg_rquickjs::Error::new_from_js("detached ArrayBuffer", "Bytes"))?;
        let bytes = unsafe { raw.as_ref() };
        Ok(Bytes(Arc::from(bytes)))
    }
}

impl<'js> IntoJs<'js> for Bytes {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        Ok(TypedArray::<u8>::new_copy(ctx.clone(), self.as_slice())?.into_value())
    }
}

impl<'js> FromJs<'js> for Value {
    fn from_js(ctx: &Ctx<'js>, value: JsValue<'js>) -> Result<Self> {
        if value.is_undefined() {
            return Ok(Value::Undefined);
        }
        if value.is_null() {
            return Ok(Value::Null);
        }
        if let Some(value) = value.as_bool() {
            return Ok(Value::Bool(value));
        }
        if let Some(value) = value.as_int() {
            return Ok(Value::Int(value));
        }
        if let Some(value) = value.as_float() {
            return Ok(Value::Float(value));
        }
        if let Some(value) = value.as_string() {
            return Ok(Value::string(value.to_string()?));
        }
        if value.is_function() {
            return Err(rwg_rquickjs::Error::new_from_js_message(
                "function",
                "rwg::Value",
                "script function handles are not supported by native modules",
            ));
        }
        if let Some(array) = value.as_array() {
            return array
                .iter::<JsValue>()
                .map(|item| Self::from_js(ctx, item?))
                .collect::<Result<Vec<_>>>()
                .map(Value::Array);
        }
        if let Some(object) = value.as_object() {
            match object_kind(object).as_deref() {
                Some(ident::LENGTH) => return Length::from_js(ctx, value).map(Value::Length),
                Some(ident::DURATION) => return Duration::from_js(ctx, value).map(Value::Duration),
                Some(ident::ANGLE) => return Angle::from_js(ctx, value).map(Value::Angle),
                Some(ident::COLOR) => return Color::from_js(ctx, value).map(Value::Color),
                Some(ident::DATE) => return DateTime::from_js(ctx, value).map(Value::Date),
                _ => {}
            }
            if object.is_array_buffer() || object.is_typed_array::<u8>() {
                return Bytes::from_js(ctx, value).map(Value::Bytes);
            }
            let mut entries = Vec::new();
            for entry in object.props::<String, JsValue>() {
                let (key, value) = entry?;
                entries.push((Value::string(key), Self::from_js(ctx, value)?));
            }
            return Ok(Value::Map(entries));
        }
        Err(rwg_rquickjs::Error::new_from_js(
            value.type_name(),
            "rwg::Value",
        ))
    }
}

impl<'js> IntoJs<'js> for Value {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<JsValue<'js>> {
        match self {
            Value::Undefined => Ok(JsValue::new_undefined(ctx.clone())),
            Value::Null => Ok(JsValue::new_null(ctx.clone())),
            Value::Bool(v) => IntoJs::into_js(v, ctx),
            Value::Int(v) => IntoJs::into_js(v, ctx),
            Value::Int64(v) => IntoJs::into_js(v, ctx),
            Value::Float(v) => IntoJs::into_js(v, ctx),
            Value::String(v) => IntoJs::into_js(v.to_string(), ctx),
            Value::Bytes(v) => v.into_js(ctx),
            Value::Array(v) => v.into_js(ctx),
            Value::Map(entries) => {
                let object = Object::new(ctx.clone())?;
                for (key, value) in entries {
                    let key = key.as_str().ok_or_else(|| {
                        rwg_rquickjs::Error::new_into_js_message(
                            "rwg::Value::Map",
                            ident::OBJECT,
                            "native-module maps require string keys",
                        )
                    })?;
                    object.set(key, value.into_js(ctx)?)?;
                }
                Ok(object.into_value())
            }
            Value::Length(v) => v.into_js(ctx),
            Value::Duration(v) => v.into_js(ctx),
            Value::Angle(v) => v.into_js(ctx),
            Value::Color(v) => v.into_js(ctx),
            Value::Date(v) => v.into_js(ctx),
            Value::Range(start, end) => IntoJs::into_js(vec![start, end], ctx),
            Value::Symbol(_) | Value::Function(_) | Value::Object(_) => {
                Err(rwg_rquickjs::Error::new_into_js_message(
                    "rwg::Value",
                    "JavaScript",
                    "this Value variant is not supported by native modules",
                ))
            }
        }
    }
}

/// A native ES module contributed by `#[rwg::es_module]`.
#[derive(Clone, Copy)]
pub struct NativeModuleRegistration {
    pub name: &'static str,
    pub origin: &'static str,
    pub declare: for<'js> fn(Ctx<'js>, &str) -> Result<Module<'js, Declared>>,
}

#[linkme::distributed_slice]
pub static NATIVE_MODULES: [NativeModuleRegistration];

pub(crate) fn registration(
    name: &str,
) -> std::result::Result<Option<NativeModuleRegistration>, String> {
    let mut found = NATIVE_MODULES.iter().filter(|module| module.name == name);
    let first = found.next().copied();
    if let (Some(first), Some(second)) = (first, found.next()) {
        return Err(format!(
            "duplicate native ES module {name:?}: {} and {}",
            first.origin, second.origin,
        ));
    }
    Ok(first)
}

pub(crate) fn validate_registrations() -> std::result::Result<(), String> {
    let mut origins = HashMap::new();
    for module in NATIVE_MODULES {
        if let Some(previous) = origins.insert(module.name, module.origin) {
            return Err(format!(
                "duplicate native ES module {:?}: {previous} and {}",
                module.name, module.origin,
            ));
        }
    }
    Ok(())
}
