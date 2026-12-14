//! `From` / `TryFrom` conversions between Rust primitives and [`Value`].

use crate::{Color, Value};
use std::sync::Arc;

macro_rules! from_int {
    ($($t:ty),*) => {$(
        impl From<$t> for Value {
            fn from(v: $t) -> Value {
                // i32 range stays Int; wider goes Int64.
                match i32::try_from(v as i64) {
                    Ok(i) if (v as i64) == (i as i64) => Value::Int(i),
                    _ => Value::Int64(v as i64),
                }
            }
        }
    )*};
}
from_int!(i8, u8, i16, u16, i32, u32, i64, isize, usize);

impl From<bool> for Value {
    fn from(v: bool) -> Value {
        Value::Bool(v)
    }
}
impl From<f32> for Value {
    fn from(v: f32) -> Value {
        Value::Float(v as f64)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Value {
        Value::Float(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Value {
        Value::String(Arc::from(v))
    }
}
impl From<String> for Value {
    fn from(v: String) -> Value {
        Value::String(Arc::from(v.as_str()))
    }
}
impl From<Arc<str>> for Value {
    fn from(v: Arc<str>) -> Value {
        Value::String(v)
    }
}
impl From<Color> for Value {
    fn from(v: Color) -> Value {
        Value::Color(v)
    }
}
impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Value {
        Value::Array(v.into_iter().map(Into::into).collect())
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Value {
        match v {
            Some(x) => x.into(),
            None => Value::Null,
        }
    }
}

/// Error from a failing [`TryFrom`] on [`Value`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TypeMismatch {
    pub expected: &'static str,
}

impl std::fmt::Display for TypeMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "value is not convertible to {}", self.expected)
    }
}
impl std::error::Error for TypeMismatch {}

macro_rules! try_from {
    ($t:ty, $name:literal, $method:ident) => {
        impl TryFrom<&Value> for $t {
            type Error = TypeMismatch;
            fn try_from(v: &Value) -> Result<$t, TypeMismatch> {
                v.$method().ok_or(TypeMismatch { expected: $name })
            }
        }
        impl TryFrom<Value> for $t {
            type Error = TypeMismatch;
            fn try_from(v: Value) -> Result<$t, TypeMismatch> {
                <$t>::try_from(&v)
            }
        }
    };
}
try_from!(bool, "bool", as_bool);
try_from!(i32, "i32", as_i32);
try_from!(i64, "i64", as_i64);
try_from!(f64, "f64", as_f64);
try_from!(Color, "color", as_color);

impl TryFrom<&Value> for String {
    type Error = TypeMismatch;
    fn try_from(v: &Value) -> Result<String, TypeMismatch> {
        v.as_str()
            .map(str::to_owned)
            .ok_or(TypeMismatch { expected: "string" })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn int_widening() {
        assert_eq!(Value::from(5i32), Value::Int(5));
        assert_eq!(Value::from(5_000_000_000i64), Value::Int64(5_000_000_000));
        assert_eq!(Value::from(200u8), Value::Int(200));
    }

    #[test]
    fn vec_and_option() {
        assert_eq!(
            Value::from(vec![1i32, 2, 3]),
            Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
        );
        assert_eq!(Value::from(None::<i32>), Value::Null);
        assert_eq!(Value::from(Some(7i32)), Value::Int(7));
    }

    #[test]
    fn try_from_roundtrip() {
        let v = Value::from("hi");
        assert_eq!(String::try_from(&v).unwrap(), "hi");
        assert!(i32::try_from(&v).is_err());
        assert_eq!(i32::try_from(Value::Int(3)).unwrap(), 3);
    }

    #[test]
    fn scalar_from_impls() {
        assert_eq!(Value::from(true), Value::Bool(true));
        assert_eq!(Value::from(1.5f32), Value::Float(1.5));
        assert_eq!(Value::from(1.5f64), Value::Float(1.5));
        assert_eq!(Value::from(String::from("s")), Value::string("s"));
        assert_eq!(Value::from(Arc::<str>::from("a")), Value::string("a"));
        assert_eq!(Value::from(Color::WHITE), Value::Color(Color::WHITE));
        assert_eq!(Value::from(-7i32), Value::Int(-7));
        assert_eq!(Value::from(-7i64), Value::Int(-7)); // fits i32 -> narrows
        assert_eq!(Value::from(u32::MAX), Value::Int64(u32::MAX as i64));
        assert_eq!(Value::from(3usize), Value::Int(3));
    }

    #[test]
    fn try_from_each_target() {
        assert!(bool::try_from(Value::Bool(true)).unwrap());
        assert!(bool::try_from(Value::Int(1)).is_err());
        assert_eq!(i64::try_from(&Value::Int(4)).unwrap(), 4);
        assert_eq!(f64::try_from(Value::Float(2.5)).unwrap(), 2.5);
        assert_eq!(
            Color::try_from(Value::Color(Color::BLACK)).unwrap(),
            Color::BLACK
        );
        assert!(Color::try_from(Value::Null).is_err());
        assert!(String::try_from(&Value::Int(1)).is_err());
    }

    #[test]
    fn type_mismatch_display_and_error() {
        let e = i32::try_from(&Value::Null).unwrap_err();
        assert_eq!(e, TypeMismatch { expected: "i32" });
        assert_eq!(e.to_string(), "value is not convertible to i32");
        let _: &dyn std::error::Error = &e;
    }

    #[test]
    fn vec_of_into_value() {
        assert_eq!(
            Value::from(vec!["a", "b"]),
            Value::Array(vec![Value::string("a"), Value::string("b")])
        );
        assert_eq!(Value::from(Some("x")), Value::string("x"));
    }
}
