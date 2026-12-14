//! `Display` for [`Value`] - a JSON-ish, human-readable rendering. Not a
//! serializer (no round-trip guarantee); use it for logs and `console`.

use crate::Value;
use std::fmt::{self, Display, Formatter};

impl Display for Value {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Value::Undefined => f.write_str("undefined"),
            Value::Null => f.write_str("null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Int(i) => write!(f, "{i}"),
            Value::Int64(i) => write!(f, "{i}"),
            Value::Float(x) => write!(f, "{x}"),
            Value::String(s) => write!(f, "{s}"),
            Value::Bytes(b) => write!(f, "[bytes; {}]", b.len()),
            Value::Array(a) => {
                f.write_str("[")?;
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{v}")?;
                }
                f.write_str("]")
            }
            Value::Map(m) => {
                f.write_str("{")?;
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                f.write_str("}")
            }
            Value::Date(d) => write!(f, "date({})", d.ms),
            Value::Length(v) => write!(f, "{v}"),
            Value::Duration(v) => write!(f, "{v}"),
            Value::Angle(v) => write!(f, "{v}"),
            Value::Color(c) => write!(f, "#{:08X}", c.to_argb()),
            Value::Range(a, b) => write!(f, "{a}..{b}"),
            Value::Symbol(s) => write!(f, "#sym{}", s.0),
            Value::Function(h) => write!(f, "[function #{}]", h.0),
            Value::Object(h) => write!(f, "[object #{}]", h.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Angle, Length};

    #[test]
    fn renders() {
        assert_eq!(Value::Undefined.to_string(), "undefined");
        assert_eq!(Value::Int(42).to_string(), "42");
        assert_eq!(Value::string("hi").to_string(), "hi");
        assert_eq!(Value::Length(Length::dip(3.0)).to_string(), "3px");
        assert_eq!(Value::Angle(Angle::deg(90.0)).to_string(), "90deg");
        assert_eq!(
            Value::Array(vec![Value::Int(1), Value::string("x")]).to_string(),
            "[1, x]"
        );
    }

    #[test]
    fn renders_every_variant() {
        use crate::{Bytes, Color, DateTime, Duration, FnHandle, ObjHandle, Symbol};
        assert_eq!(Value::Null.to_string(), "null");
        assert_eq!(Value::Bool(true).to_string(), "true");
        assert_eq!(Value::Int64(-9).to_string(), "-9");
        assert_eq!(Value::Float(1.25).to_string(), "1.25");
        assert_eq!(
            Value::Bytes(Bytes::new(vec![0u8; 4])).to_string(),
            "[bytes; 4]"
        );
        assert_eq!(
            Value::Map(vec![
                (Value::string("k"), Value::Int(1)),
                (Value::string("j"), Value::Int(2)),
            ])
            .to_string(),
            "{k: 1, j: 2}"
        );
        assert_eq!(
            Value::Date(DateTime {
                ms: 1000,
                has_time: true,
                utc: true
            })
            .to_string(),
            "date(1000)"
        );
        assert_eq!(Value::Duration(Duration::seconds(0.3)).to_string(), "0.3s");
        assert_eq!(Value::Color(Color::rgb(255, 0, 0)).to_string(), "#FFFF0000");
        assert_eq!(Value::Range(1, 5).to_string(), "1..5");
        assert_eq!(Value::Symbol(Symbol(7)).to_string(), "#sym7");
        assert_eq!(Value::Function(FnHandle(2)).to_string(), "[function #2]");
        assert_eq!(Value::Object(ObjHandle(3)).to_string(), "[object #3]");
        assert_eq!(Value::Array(vec![]).to_string(), "[]");
        assert_eq!(Value::Map(vec![]).to_string(), "{}");
    }
}
