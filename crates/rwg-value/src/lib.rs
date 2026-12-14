//! `rwg-value` - the dynamic [`Value`] variant.
//!
//! A tagged dynamic value, one variant per JS/CSS-ish primitive kind. It is
//! the currency for:
//!
//! * host <-> script interop (`Element.invoke`, `Window.mediaVar`, return values),
//! * behavior events payloads,
//! * attribute / CSS-ish typed literals (`length`, `angle`, `duration`, `color`),
//! * the future C ABI.
//!
//! The type is deliberately dependency-free and `'static` + [`Clone`]. Script
//! objects and functions are held behind opaque handles ([`ObjHandle`],
//! [`FnHandle`]) so a `Value` never borrows a live script context.

// the API docs on the site leave the sources out: they are in the repository
#![doc(html_no_source)]
#![forbid(unsafe_code)]

pub mod bytecode;
mod color;
mod convert;
mod display;
pub mod names;
pub mod shorthand;
mod units;

pub use color::{Color, ParseColorError};
pub use units::{Angle, AngleUnit, Duration, DurationUnit, Length, LengthUnit, ParseUnitError};

use std::sync::Arc;

/// Opaque reference to a script-side object (or a native asset exposed to script).
///
/// The numeric id is assigned by `rwg-script`; `0` is reserved for "detached".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ObjHandle(pub u64);

/// Opaque reference to a callable (script function or registered native fn).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FnHandle(pub u64);

/// Interned symbol id (atom). Assigned by `rwg-dom`'s atom table or the script
/// runtime; kept here so `Value::Symbol` needs no cross-crate dependency.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Symbol(pub u32);

/// Immutable byte buffer. Cheap to clone (`Arc`).
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Bytes(pub Arc<[u8]>);

impl Bytes {
    pub fn new(data: impl Into<Arc<[u8]>>) -> Self {
        Bytes(data.into())
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// A calendar instant. `ms` is milliseconds since the Unix epoch.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DateTime {
    pub ms: i64,
    /// `false` => date-only (time component is not meaningful).
    pub has_time: bool,
    /// `true` => the instant is expressed in UTC, `false` => local.
    pub utc: bool,
}

/// Discriminant of [`Value`], stable for the C ABI.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[repr(u8)]
pub enum ValueType {
    Undefined = 0,
    Null = 1,
    Bool = 2,
    Int = 3,
    Int64 = 4,
    Float = 5,
    String = 6,
    Bytes = 7,
    Array = 8,
    Map = 9,
    Date = 10,
    Length = 11,
    Duration = 12,
    Angle = 13,
    Color = 14,
    Range = 15,
    Symbol = 16,
    Function = 17,
    Object = 18,
}

/// Dynamic value. See the module docs.
///
/// `Map` preserves insertion order and is a `Vec` of pairs rather than a hash
/// map because it is usually tiny and order matters for round-tripping.
#[derive(Clone, Debug, Default)]
pub enum Value {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Int(i32),
    Int64(i64),
    Float(f64),
    String(Arc<str>),
    Bytes(Bytes),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Date(DateTime),
    Length(Length),
    Duration(Duration),
    Angle(Angle),
    Color(Color),
    Range(i64, i64),
    Symbol(Symbol),
    Function(FnHandle),
    Object(ObjHandle),
}

impl Value {
    // --- constructors -------------------------------------------------------

    pub fn string(s: impl AsRef<str>) -> Self {
        Value::String(Arc::from(s.as_ref()))
    }

    pub fn bytes(b: impl Into<Arc<[u8]>>) -> Self {
        Value::Bytes(Bytes::new(b))
    }

    pub fn px(v: f32) -> Self {
        Self::dip(v)
    }

    /// Create a canonical device-independent length. CSS `px` and `dip` both
    /// normalize to this unit during parsing.
    pub fn dip(v: f32) -> Self {
        Value::Length(Length::dip(v))
    }

    pub fn percent(v: f32) -> Self {
        Value::Length(Length::percent(v))
    }

    // --- type introspection ----------------------------------------------

    pub fn value_type(&self) -> ValueType {
        match self {
            Value::Undefined => ValueType::Undefined,
            Value::Null => ValueType::Null,
            Value::Bool(_) => ValueType::Bool,
            Value::Int(_) => ValueType::Int,
            Value::Int64(_) => ValueType::Int64,
            Value::Float(_) => ValueType::Float,
            Value::String(_) => ValueType::String,
            Value::Bytes(_) => ValueType::Bytes,
            Value::Array(_) => ValueType::Array,
            Value::Map(_) => ValueType::Map,
            Value::Date(_) => ValueType::Date,
            Value::Length(..) => ValueType::Length,
            Value::Duration(..) => ValueType::Duration,
            Value::Angle(..) => ValueType::Angle,
            Value::Color(_) => ValueType::Color,
            Value::Range(..) => ValueType::Range,
            Value::Symbol(_) => ValueType::Symbol,
            Value::Function(_) => ValueType::Function,
            Value::Object(_) => ValueType::Object,
        }
    }

    pub fn is_undefined(&self) -> bool {
        matches!(self, Value::Undefined)
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    /// `true` for `undefined`, `null`, `false`, `0`, `0.0`, `""`, empty array/map.
    pub fn is_falsy(&self) -> bool {
        match self {
            Value::Undefined | Value::Null => true,
            Value::Bool(b) => !b,
            Value::Int(i) => *i == 0,
            Value::Int64(i) => *i == 0,
            Value::Float(f) => *f == 0.0 || f.is_nan(),
            Value::String(s) => s.is_empty(),
            Value::Bytes(b) => b.is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Map(m) => m.is_empty(),
            _ => false,
        }
    }
    pub fn is_truthy(&self) -> bool {
        !self.is_falsy()
    }

    // --- accessors --------------------------------------------------------

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Int64(i) => i32::try_from(*i).ok(),
            Value::Float(f) if f.fract() == 0.0 => Some(*f as i32),
            Value::Bool(b) => Some(*b as i32),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i as i64),
            Value::Int64(i) => Some(*i),
            Value::Float(f) if f.fract() == 0.0 => Some(*f as i64),
            Value::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Int64(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Length(v) => Some(v.value as f64),
            Value::Duration(v) => Some(v.value),
            Value::Angle(v) => Some(v.value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(a) => Some(a),
            _ => None,
        }
    }

    pub fn as_color(&self) -> Option<Color> {
        match self {
            Value::Color(c) => Some(*c),
            _ => None,
        }
    }

    /// Angle normalised to radians, regardless of the stored unit.
    pub fn as_radians(&self) -> Option<f64> {
        match self {
            Value::Angle(v) => Some(v.unit.to_radians(v.value)),
            _ => None,
        }
    }

    /// Duration normalised to seconds.
    pub fn as_seconds(&self) -> Option<f64> {
        match self {
            Value::Duration(v) => Some(v.unit.to_seconds(v.value)),
            _ => None,
        }
    }

    pub fn to_json(&self) -> String {
        match self {
            Value::Undefined | Value::Null => "null".into(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Int64(i) => i.to_string(),
            Value::Float(f) => {
                if f.is_finite() {
                    f.to_string()
                } else {
                    "null".into()
                }
            }
            Value::String(s) => json_string(s),
            Value::Symbol(_) => "null".into(),
            Value::Length(x) => x.value.to_string(),
            Value::Duration(x) => x.unit.to_seconds(x.value).to_string(),
            Value::Angle(x) => x.unit.to_radians(x.value).to_string(),
            Value::Color(c) => json_string(&format!("#{:08X}", c.to_argb())),
            Value::Range(a, b) => format!("[{a},{b}]"),
            Value::Date(d) => d.ms.to_string(),
            Value::Bytes(b) => format!("[bytes;{}]", b.len()),
            Value::Array(items) => {
                let inner: Vec<String> = items.iter().map(Value::to_json).collect();
                format!("[{}]", inner.join(","))
            }
            Value::Map(pairs) => {
                let inner: Vec<String> = pairs
                    .iter()
                    .map(|(k, val)| format!("{}:{}", json_string(&k.to_string()), val.to_json()))
                    .collect();
                format!("{{{}}}", inner.join(","))
            }
            Value::Function(_) | Value::Object(_) => "null".into(),
        }
    }

    // --- map helpers ----------------------------------------------------

    /// Look up a string key in a `Map`.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m
                .iter()
                .find(|(k, _)| k.as_str() == Some(key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    /// Index into an `Array`.
    pub fn at(&self, index: usize) -> Option<&Value> {
        match self {
            Value::Array(a) => a.get(index),
            _ => None,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Value::Array(a) => a.len(),
            Value::Map(m) => m.len(),
            Value::String(s) => s.chars().count(),
            Value::Bytes(b) => b.len(),
            _ => 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Structural equality. Numeric cross-type compares (`Int(1) == Float(1.0)`)
/// succeed; `Object`/`Function` compare by handle identity.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        use Value::*;
        match (self, other) {
            (Undefined, Undefined) | (Null, Null) => true,
            (Bool(a), Bool(b)) => a == b,
            (String(a), String(b)) => a == b,
            (Bytes(a), Bytes(b)) => a == b,
            (Array(a), Array(b)) => a == b,
            (Map(a), Map(b)) => a == b,
            (Date(a), Date(b)) => a.ms == b.ms && a.has_time == b.has_time,
            (Length(a), Length(b)) => a == b,
            (Duration(..), Duration(..)) => self.as_seconds() == other.as_seconds(),
            (Angle(..), Angle(..)) => self.as_radians() == other.as_radians(),
            (Color(a), Color(b)) => a == b,
            (Range(a0, a1), Range(b0, b1)) => a0 == b0 && a1 == b1,
            (Symbol(a), Symbol(b)) => a == b,
            (Function(a), Function(b)) => a == b,
            (Object(a), Object(b)) => a == b,
            // numeric coercions
            _ => match (self.as_f64(), other.as_f64()) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            },
        }
    }
}

/// `s` as a JSON string literal.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_tags() {
        assert_eq!(Value::Undefined.value_type(), ValueType::Undefined);
        assert_eq!(Value::Int(1).value_type(), ValueType::Int);
        assert_eq!(Value::px(3.0).value_type(), ValueType::Length);
    }

    #[test]
    fn truthiness() {
        assert!(Value::Undefined.is_falsy());
        assert!(Value::Int(0).is_falsy());
        assert!(Value::string("").is_falsy());
        assert!(Value::Int(1).is_truthy());
        assert!(Value::string("x").is_truthy());
        assert!(Value::Array(vec![]).is_falsy());
    }

    #[test]
    fn numeric_accessors_and_eq() {
        assert_eq!(Value::Int(2).as_f64(), Some(2.0));
        assert_eq!(Value::Float(2.0), Value::Int(2));
        assert_eq!(Value::Int64(5).as_i32(), Some(5));
        assert_ne!(Value::Int(2), Value::string("2"));
    }

    #[test]
    fn map_and_array_access() {
        let v = Value::Map(vec![
            (Value::string("a"), Value::Int(1)),
            (Value::string("b"), Value::string("two")),
        ]);
        assert_eq!(v.get("a"), Some(&Value::Int(1)));
        assert_eq!(v.get("b").and_then(Value::as_str), Some("two"));
        assert_eq!(v.get("missing"), None);

        let a = Value::Array(vec![Value::Int(10), Value::Int(20)]);
        assert_eq!(a.at(1), Some(&Value::Int(20)));
        assert_eq!(a.len(), 2);
    }

    #[test]
    fn unit_normalisation() {
        assert_eq!(
            Value::Angle(Angle::deg(180.0)).as_radians(),
            Some(std::f64::consts::PI)
        );
        assert_eq!(
            Value::Duration(Duration::ms(1500.0)).as_seconds(),
            Some(1.5)
        );
        // cross-unit equality
        assert_eq!(
            Value::Angle(Angle::deg(180.0)),
            Value::Angle(Angle::rad(std::f64::consts::PI))
        );
    }

    #[test]
    fn value_type_covers_every_variant() {
        let cases = [
            (Value::Undefined, ValueType::Undefined),
            (Value::Null, ValueType::Null),
            (Value::Bool(true), ValueType::Bool),
            (Value::Int(0), ValueType::Int),
            (Value::Int64(0), ValueType::Int64),
            (Value::Float(0.0), ValueType::Float),
            (Value::string("s"), ValueType::String),
            (Value::bytes(vec![1u8]), ValueType::Bytes),
            (Value::Array(vec![]), ValueType::Array),
            (Value::Map(vec![]), ValueType::Map),
            (
                Value::Date(DateTime {
                    ms: 0,
                    has_time: false,
                    utc: true,
                }),
                ValueType::Date,
            ),
            (Value::percent(1.0), ValueType::Length),
            (Value::Duration(Duration::seconds(1.0)), ValueType::Duration),
            (Value::Angle(Angle::rad(1.0)), ValueType::Angle),
            (Value::Color(Color::BLACK), ValueType::Color),
            (Value::Range(0, 1), ValueType::Range),
            (Value::Symbol(Symbol(1)), ValueType::Symbol),
            (Value::Function(FnHandle(1)), ValueType::Function),
            (Value::Object(ObjHandle(1)), ValueType::Object),
        ];
        for (v, t) in cases {
            assert_eq!(v.value_type(), t, "{v:?}");
        }
    }

    #[test]
    fn falsy_edge_cases() {
        assert!(Value::Float(f64::NAN).is_falsy());
        assert!(Value::Int64(0).is_falsy());
        assert!(Value::bytes(Vec::<u8>::new()).is_falsy());
        assert!(Value::Map(vec![]).is_falsy());
        assert!(!Value::Float(0.1).is_falsy());
        assert!(!Value::Color(Color::BLACK).is_falsy()); // non-scalar -> truthy
        assert!(Value::Bool(false).is_falsy());
        assert!(!Value::Bool(true).is_falsy());
    }

    #[test]
    fn null_and_undefined_predicates() {
        assert!(Value::Null.is_null());
        assert!(!Value::Null.is_undefined());
        assert!(Value::Undefined.is_undefined());
        assert!(!Value::Undefined.is_null());
    }

    #[test]
    fn every_accessor() {
        assert_eq!(Value::Bool(true).as_bool(), Some(true));
        assert_eq!(Value::Int(1).as_bool(), None);

        assert_eq!(Value::Int64(9).as_i32(), Some(9));
        assert_eq!(Value::Int64(i64::MAX).as_i32(), None);
        assert_eq!(Value::Float(3.0).as_i32(), Some(3));
        assert_eq!(Value::Float(3.5).as_i32(), None);
        assert_eq!(Value::Bool(true).as_i32(), Some(1));

        assert_eq!(Value::Int(7).as_i64(), Some(7));
        assert_eq!(Value::Int64(1 << 40).as_i64(), Some(1 << 40));
        assert_eq!(Value::Float(4.0).as_i64(), Some(4));
        assert_eq!(Value::Bool(false).as_i64(), Some(0));
        assert_eq!(Value::string("x").as_i64(), None);

        assert_eq!(Value::Int64(2).as_f64(), Some(2.0));
        assert_eq!(Value::px(5.0).as_f64(), Some(5.0));
        assert_eq!(Value::Duration(Duration::seconds(1.0)).as_f64(), Some(1.0));
        assert_eq!(Value::Angle(Angle::rad(1.0)).as_f64(), Some(1.0));
        assert_eq!(Value::Null.as_f64(), None);

        assert_eq!(Value::string("hi").as_str(), Some("hi"));
        assert_eq!(Value::Int(1).as_str(), None);

        assert_eq!(Value::bytes(vec![1u8, 2]).as_bytes(), Some(&[1u8, 2][..]));
        assert_eq!(Value::Null.as_bytes(), None);

        assert_eq!(
            Value::Array(vec![Value::Int(1)]).as_array(),
            Some(&[Value::Int(1)][..])
        );
        assert_eq!(Value::Null.as_array(), None);

        assert_eq!(Value::Color(Color::WHITE).as_color(), Some(Color::WHITE));
        assert_eq!(Value::Null.as_color(), None);

        assert_eq!(
            Value::Angle(Angle::new(0.5, AngleUnit::Turn)).as_radians(),
            Some(std::f64::consts::PI)
        );
        assert_eq!(Value::Int(1).as_radians(), None);
        assert_eq!(
            Value::Duration(Duration::seconds(2.0)).as_seconds(),
            Some(2.0)
        );
        assert_eq!(Value::Int(1).as_seconds(), None);
    }

    #[test]
    fn len_and_is_empty_across_kinds() {
        assert_eq!(Value::string("abcd").len(), 4);
        assert_eq!(Value::bytes(vec![0u8; 3]).len(), 3);
        assert_eq!(Value::Map(vec![(Value::Int(1), Value::Int(2))]).len(), 1);
        assert_eq!(Value::Int(9).len(), 0);
        assert!(Value::string("").is_empty());
        assert!(!Value::string("x").is_empty());
        assert!(Value::Int(0).is_empty()); // scalars report len 0
    }

    #[test]
    fn get_and_at_wrong_kinds() {
        assert_eq!(Value::Int(1).get("k"), None);
        assert_eq!(Value::Int(1).at(0), None);
        assert_eq!(Value::Array(vec![Value::Int(1)]).at(9), None);
        // a Map with a non-string key is skipped by `get`
        let m = Value::Map(vec![(Value::Int(0), Value::string("v"))]);
        assert_eq!(m.get("0"), None);
    }

    #[test]
    fn partial_eq_every_branch() {
        use Value::*;
        assert_eq!(Undefined, Undefined);
        assert_eq!(Null, Null);
        assert_ne!(Null, Undefined);
        assert_eq!(
            Bytes(super::Bytes::new(vec![1u8])),
            Bytes(super::Bytes::new(vec![1u8]))
        );
        assert_eq!(Map(vec![(Int(1), Int(2))]), Map(vec![(Int(1), Int(2))]));
        let d = |ms| {
            Date(DateTime {
                ms,
                has_time: true,
                utc: false,
            })
        };
        assert_eq!(d(10), d(10));
        assert_ne!(d(10), d(11));
        assert_eq!(Value::px(1.0), Value::px(1.0));
        assert_ne!(Value::px(1.0), Value::percent(1.0));
        assert_eq!(Range(1, 2), Range(1, 2));
        assert_ne!(Range(1, 2), Range(1, 3));
        assert_eq!(Symbol(super::Symbol(3)), Symbol(super::Symbol(3)));
        assert_ne!(Symbol(super::Symbol(1)), Symbol(super::Symbol(2)));
        assert_eq!(Function(FnHandle(1)), Function(FnHandle(1)));
        assert_ne!(Function(FnHandle(1)), Function(FnHandle(2)));
        assert_eq!(Object(ObjHandle(1)), Object(ObjHandle(1)));
        assert_eq!(Int64(3), Float(3.0)); // cross-type numeric
        assert_ne!(Color(super::Color::BLACK), Int(0)); // incompatible -> false
    }

    #[test]
    fn bytes_helper_type() {
        let b = Bytes::new(vec![9u8, 8, 7]);
        assert_eq!(b.len(), 3);
        assert!(!b.is_empty());
        assert_eq!(b.as_slice(), &[9, 8, 7]);
        assert!(Bytes::default().is_empty());
    }

    #[test]
    fn constructors_and_default() {
        assert_eq!(
            Value::string(String::from("a")),
            Value::String(Arc::from("a"))
        );
        assert!(matches!(Value::bytes(vec![1u8]), Value::Bytes(_)));
        assert_eq!(Value::px(2.0), Value::Length(Length::dip(2.0)));
        assert_eq!(Value::percent(50.0), Value::Length(Length::percent(50.0)));
        assert_eq!(Value::default(), Value::Undefined);
    }
}
