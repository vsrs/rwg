//! Typed literal units carried by [`crate::Value`] - `length` / `angle` /
//! `duration` and friends, so an author-written `12px` or `0.3s` survives the
//! host <-> script <-> ABI boundary without collapsing to a bare `f64` (ADR-0002).

use crate::names::ident;
use std::str::FromStr;

/// Error returned when a typed CSS unit value cannot be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseUnitError {
    kind: &'static str,
    input: String,
}

impl ParseUnitError {
    fn new(kind: &'static str, input: &str) -> Self {
        Self {
            kind,
            input: input.to_owned(),
        }
    }
}

impl std::fmt::Display for ParseUnitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid {}: {:?}", self.kind, self.input)
    }
}

impl std::error::Error for ParseUnitError {}

/// Canonical engine length unit. CSS `px` and `dip` both parse to `Dip`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum LengthUnit {
    /// Device-independent pixel (`1/96in`).
    Dip,
    Percent,
    Em,
    Rem,
    Ex,
    Ch,
    Vw,
    Vh,
    Vmin,
    Vmax,
    Cqw,
    Cqh,
    Cqi,
    Cqb,
    Cqmin,
    Cqmax,
    Pt,
    Pc,
    In,
    Cm,
    Mm,
    /// `flex(*)` weight - a proportional unit. `1` == `1*`.
    Flex,
}

impl LengthUnit {
    pub fn suffix(self) -> &'static str {
        match self {
            LengthUnit::Dip => "dip",
            LengthUnit::Percent => "%",
            LengthUnit::Em => ident::EM,
            LengthUnit::Rem => "rem",
            LengthUnit::Ex => "ex",
            LengthUnit::Ch => "ch",
            LengthUnit::Vw => "vw",
            LengthUnit::Vh => "vh",
            LengthUnit::Vmin => "vmin",
            LengthUnit::Vmax => "vmax",
            LengthUnit::Cqw => "cqw",
            LengthUnit::Cqh => "cqh",
            LengthUnit::Cqi => "cqi",
            LengthUnit::Cqb => "cqb",
            LengthUnit::Cqmin => "cqmin",
            LengthUnit::Cqmax => "cqmax",
            LengthUnit::Pt => "pt",
            LengthUnit::Pc => "pc",
            LengthUnit::In => "in",
            LengthUnit::Cm => "cm",
            LengthUnit::Mm => "mm",
            LengthUnit::Flex => "*",
        }
    }

    /// Absolute lengths resolve to the engine's canonical DIPs without layout
    /// context.
    pub fn to_dip(self, v: f32) -> Option<f32> {
        Some(match self {
            LengthUnit::Dip => v,
            LengthUnit::Pt => v * 96.0 / 72.0,
            LengthUnit::Pc => v * 16.0,
            LengthUnit::In => v * 96.0,
            LengthUnit::Cm => v * 96.0 / 2.54,
            LengthUnit::Mm => v * 96.0 / 25.4,
            _ => return None,
        })
    }
}

/// A length with its authored unit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Length {
    pub value: f32,
    pub unit: LengthUnit,
}

impl Length {
    pub const fn new(value: f32, unit: LengthUnit) -> Self {
        Self { value, unit }
    }
    pub const fn dip(value: f32) -> Self {
        Self::new(value, LengthUnit::Dip)
    }
    pub const fn px(value: f32) -> Self {
        Self::dip(value)
    }
    pub const fn percent(value: f32) -> Self {
        Self::new(value, LengthUnit::Percent)
    }
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseUnitError> {
        value.as_ref().parse()
    }
}

impl std::fmt::Display for Length {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let suffix = if self.unit == LengthUnit::Dip {
            "px"
        } else {
            self.unit.suffix()
        };
        write!(f, "{}{}", self.value, suffix)
    }
}

impl FromStr for Length {
    type Err = ParseUnitError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.trim();
        let lower = input.to_ascii_lowercase();
        const UNITS: [(&str, LengthUnit); 23] = [
            ("cqmin", LengthUnit::Cqmin),
            ("cqmax", LengthUnit::Cqmax),
            ("vmin", LengthUnit::Vmin),
            ("vmax", LengthUnit::Vmax),
            ("cqw", LengthUnit::Cqw),
            ("cqh", LengthUnit::Cqh),
            ("cqi", LengthUnit::Cqi),
            ("cqb", LengthUnit::Cqb),
            ("rem", LengthUnit::Rem),
            ("dip", LengthUnit::Dip),
            ("px", LengthUnit::Dip),
            (ident::EM, LengthUnit::Em),
            ("ex", LengthUnit::Ex),
            ("ch", LengthUnit::Ch),
            ("vw", LengthUnit::Vw),
            ("vh", LengthUnit::Vh),
            ("pt", LengthUnit::Pt),
            ("pc", LengthUnit::Pc),
            ("in", LengthUnit::In),
            ("cm", LengthUnit::Cm),
            ("mm", LengthUnit::Mm),
            ("%", LengthUnit::Percent),
            ("*", LengthUnit::Flex),
        ];
        for (suffix, unit) in UNITS {
            if let Some(number) = lower.strip_suffix(suffix) {
                let number = &input[..number.len()];
                let value: f32 = number
                    .trim()
                    .parse()
                    .map_err(|_| ParseUnitError::new(ident::LENGTH, input))?;
                if !value.is_finite() {
                    return Err(ParseUnitError::new(ident::LENGTH, input));
                }
                return Ok(Self::new(value, unit));
            }
        }
        Err(ParseUnitError::new(ident::LENGTH, input))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DurationUnit {
    S,
    Ms,
}

/// A duration with its authored unit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Duration {
    pub value: f64,
    pub unit: DurationUnit,
}

impl Duration {
    pub const fn new(value: f64, unit: DurationUnit) -> Self {
        Self { value, unit }
    }
    pub const fn seconds(value: f64) -> Self {
        Self::new(value, DurationUnit::S)
    }
    pub const fn ms(value: f64) -> Self {
        Self::new(value, DurationUnit::Ms)
    }
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseUnitError> {
        value.as_ref().parse()
    }
}

impl std::fmt::Display for Duration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.value, self.unit.suffix())
    }
}

impl FromStr for Duration {
    type Err = ParseUnitError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.trim();
        let lower = input.to_ascii_lowercase();
        let (number, unit) = lower
            .strip_suffix(ident::MS)
            .map(|v| (v, DurationUnit::Ms))
            .or_else(|| lower.strip_suffix('s').map(|v| (v, DurationUnit::S)))
            .ok_or_else(|| ParseUnitError::new(ident::DURATION, input))?;
        let value: f64 = input[..number.len()]
            .trim()
            .parse()
            .map_err(|_| ParseUnitError::new(ident::DURATION, input))?;
        if !value.is_finite() {
            return Err(ParseUnitError::new(ident::DURATION, input));
        }
        Ok(Self::new(value, unit))
    }
}

impl DurationUnit {
    pub fn to_seconds(self, v: f64) -> f64 {
        match self {
            DurationUnit::S => v,
            DurationUnit::Ms => v / 1000.0,
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            DurationUnit::S => ident::S,
            DurationUnit::Ms => ident::MS,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AngleUnit {
    Rad,
    Deg,
    Grad,
    Turn,
}

/// An angle with its authored unit.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Angle {
    pub value: f64,
    pub unit: AngleUnit,
}

impl Angle {
    pub const fn new(value: f64, unit: AngleUnit) -> Self {
        Self { value, unit }
    }
    pub const fn rad(value: f64) -> Self {
        Self::new(value, AngleUnit::Rad)
    }
    pub const fn deg(value: f64) -> Self {
        Self::new(value, AngleUnit::Deg)
    }
    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseUnitError> {
        value.as_ref().parse()
    }
}

impl std::fmt::Display for Angle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.value, self.unit.suffix())
    }
}

impl FromStr for Angle {
    type Err = ParseUnitError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.trim();
        let lower = input.to_ascii_lowercase();
        let (number, unit) = [
            ("turn", AngleUnit::Turn),
            ("grad", AngleUnit::Grad),
            ("deg", AngleUnit::Deg),
            ("rad", AngleUnit::Rad),
        ]
        .into_iter()
        .find_map(|(suffix, unit)| lower.strip_suffix(suffix).map(|v| (v, unit)))
        .ok_or_else(|| ParseUnitError::new(ident::ANGLE, input))?;
        let value: f64 = input[..number.len()]
            .trim()
            .parse()
            .map_err(|_| ParseUnitError::new(ident::ANGLE, input))?;
        if !value.is_finite() {
            return Err(ParseUnitError::new(ident::ANGLE, input));
        }
        Ok(Self::new(value, unit))
    }
}

macro_rules! try_from_strings {
    ($type:ty) => {
        impl TryFrom<&str> for $type {
            type Error = ParseUnitError;
            fn try_from(value: &str) -> Result<Self, Self::Error> {
                value.parse()
            }
        }
        impl TryFrom<String> for $type {
            type Error = ParseUnitError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                value.parse()
            }
        }
        impl TryFrom<&String> for $type {
            type Error = ParseUnitError;
            fn try_from(value: &String) -> Result<Self, Self::Error> {
                value.parse()
            }
        }
    };
}

try_from_strings!(Length);
try_from_strings!(Duration);
try_from_strings!(Angle);

impl AngleUnit {
    pub fn to_radians(self, v: f64) -> f64 {
        use std::f64::consts::PI;
        match self {
            AngleUnit::Rad => v,
            AngleUnit::Deg => v * PI / 180.0,
            AngleUnit::Grad => v * PI / 200.0,
            AngleUnit::Turn => v * 2.0 * PI,
        }
    }
    pub fn suffix(self) -> &'static str {
        match self {
            AngleUnit::Rad => "rad",
            AngleUnit::Deg => "deg",
            AngleUnit::Grad => "grad",
            AngleUnit::Turn => "turn",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_LEN: [LengthUnit; 22] = [
        LengthUnit::Dip,
        LengthUnit::Percent,
        LengthUnit::Em,
        LengthUnit::Rem,
        LengthUnit::Ex,
        LengthUnit::Ch,
        LengthUnit::Vw,
        LengthUnit::Vh,
        LengthUnit::Vmin,
        LengthUnit::Vmax,
        LengthUnit::Cqw,
        LengthUnit::Cqh,
        LengthUnit::Cqi,
        LengthUnit::Cqb,
        LengthUnit::Cqmin,
        LengthUnit::Cqmax,
        LengthUnit::Pt,
        LengthUnit::Pc,
        LengthUnit::In,
        LengthUnit::Cm,
        LengthUnit::Mm,
        LengthUnit::Flex,
    ];

    #[test]
    fn length_suffixes_unique_and_present() {
        let mut seen = std::collections::HashSet::new();
        for u in ALL_LEN {
            assert!(!u.suffix().is_empty());
            assert!(seen.insert(u.suffix()), "duplicate suffix {u:?}");
        }
        assert_eq!(LengthUnit::Percent.suffix(), "%");
        assert_eq!(LengthUnit::Flex.suffix(), "*");
    }

    #[test]
    fn length_to_dip_absolute_only() {
        assert_eq!(LengthUnit::Dip.to_dip(10.0), Some(10.0));
        assert_eq!(LengthUnit::In.to_dip(1.0), Some(96.0));
        assert_eq!(LengthUnit::Pc.to_dip(1.0), Some(16.0));
        assert_eq!(LengthUnit::Pt.to_dip(72.0), Some(96.0));
        assert!((LengthUnit::Cm.to_dip(2.54).unwrap() - 96.0).abs() < 1e-3);
        assert!((LengthUnit::Mm.to_dip(25.4).unwrap() - 96.0).abs() < 1e-3);
        for u in [
            LengthUnit::Percent,
            LengthUnit::Em,
            LengthUnit::Rem,
            LengthUnit::Ex,
            LengthUnit::Ch,
            LengthUnit::Vw,
            LengthUnit::Vh,
            LengthUnit::Vmin,
            LengthUnit::Vmax,
            LengthUnit::Cqw,
            LengthUnit::Cqh,
            LengthUnit::Cqi,
            LengthUnit::Cqb,
            LengthUnit::Cqmin,
            LengthUnit::Cqmax,
            LengthUnit::Flex,
        ] {
            assert_eq!(u.to_dip(1.0), None, "{u:?}");
        }
    }

    #[test]
    fn duration_conversion_and_suffix() {
        assert_eq!(DurationUnit::S.to_seconds(2.0), 2.0);
        assert_eq!(DurationUnit::Ms.to_seconds(2500.0), 2.5);
        assert_eq!(DurationUnit::S.suffix(), "s");
        assert_eq!(DurationUnit::Ms.suffix(), "ms");
    }

    #[test]
    fn angle_conversion_and_suffix() {
        use std::f64::consts::PI;
        assert_eq!(AngleUnit::Rad.to_radians(PI), PI);
        assert!((AngleUnit::Deg.to_radians(180.0) - PI).abs() < 1e-12);
        assert!((AngleUnit::Grad.to_radians(200.0) - PI).abs() < 1e-12);
        assert!((AngleUnit::Turn.to_radians(1.0) - 2.0 * PI).abs() < 1e-12);
        for (u, s) in [
            (AngleUnit::Rad, "rad"),
            (AngleUnit::Deg, "deg"),
            (AngleUnit::Grad, "grad"),
            (AngleUnit::Turn, "turn"),
        ] {
            assert_eq!(u.suffix(), s);
        }
    }

    #[test]
    fn typed_values_parse_strings() {
        assert_eq!(Length::parse(" 12PX "), Ok(Length::dip(12.0)));
        assert_eq!(
            Length::try_from("25cqmin"),
            Ok(Length::new(25.0, LengthUnit::Cqmin))
        );
        assert_eq!(Duration::parse("250MS"), Ok(Duration::ms(250.0)));
        assert_eq!(
            Angle::parse("0.5TURN"),
            Ok(Angle::new(0.5, AngleUnit::Turn))
        );
        assert!(Length::parse("NaNpx").is_err());
        assert!(Duration::parse("1 minute").is_err());
        assert!(Angle::parse("90").is_err());
    }
}
