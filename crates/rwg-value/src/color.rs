//! sRGB colour with straight (non-premultiplied) alpha.

use std::str::FromStr;

/// Error returned when a CSS color string cannot be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseColorError(pub String);

impl std::fmt::Display for ParseColorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid color: {:?}", self.0)
    }
}

impl std::error::Error for ParseColorError {}

/// 8-bit-per-channel sRGB colour, straight alpha.
///
/// Stored as separate channels rather than a packed `u32` so byte order is
/// never ambiguous at an API boundary.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };
    pub const BLACK: Color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };
    pub const WHITE: Color = Color {
        r: 255,
        g: 255,
        b: 255,
        a: 255,
    };

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Color { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub fn parse(value: impl AsRef<str>) -> Result<Self, ParseColorError> {
        value.as_ref().parse()
    }

    /// From `0xAARRGGBB`.
    pub const fn from_argb(v: u32) -> Self {
        Color {
            a: (v >> 24) as u8,
            r: (v >> 16) as u8,
            g: (v >> 8) as u8,
            b: v as u8,
        }
    }

    /// To `0xAARRGGBB`.
    pub const fn to_argb(self) -> u32 {
        (self.a as u32) << 24 | (self.r as u32) << 16 | (self.g as u32) << 8 | self.b as u32
    }

    pub fn is_opaque(self) -> bool {
        self.a == 255
    }

    pub fn is_transparent(self) -> bool {
        self.a == 0
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Color { a, ..self }
    }

    /// `t` of the way from `self` to `other` in premultiplied sRGB - CSS's
    /// rule for mixing colours (`color-mix()`, transitions): mixing with
    /// `transparent` keeps the colour and fades it, rather than darkening it
    /// toward black. `t` may leave `[0, 1]` (an easing's overshoot); the
    /// channels are clamped.
    pub fn mix_premultiplied(self, other: Color, t: f32) -> Color {
        let (aa, ba) = (self.a as f32 / 255.0, other.a as f32 / 255.0);
        let alpha = (aa + (ba - aa) * t).clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return Color::TRANSPARENT;
        }
        let ch = |ca: u8, cb: u8| {
            let (pa, pb) = (ca as f32 * aa, cb as f32 * ba);
            ((pa + (pb - pa) * t) / alpha).round().clamp(0.0, 255.0) as u8
        };
        Color::rgba(
            ch(self.r, other.r),
            ch(self.g, other.g),
            ch(self.b, other.b),
            (alpha * 255.0).round() as u8,
        )
    }

    /// Linear interpolation in sRGB space (cheap; not perceptually uniform).
    pub fn lerp(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color {
            r: mix(self.r, other.r),
            g: mix(self.g, other.g),
            b: mix(self.b, other.b),
            a: mix(self.a, other.a),
        }
    }

    /// Channels as `[0.0, 1.0]` f32, straight alpha, sRGB (non-linear).
    pub fn to_f32_straight(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }
}

impl FromStr for Color {
    type Err = ParseColorError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let input = input.trim();
        if let Some(hex) = input.strip_prefix('#') {
            let byte = |pair: &str| u8::from_str_radix(pair, 16).ok();
            return match hex.len() {
                3 | 4 => {
                    let mut chars = hex.chars();
                    let mut channel = || {
                        chars
                            .next()
                            .and_then(|c| c.to_digit(16))
                            .map(|v| (v * 17) as u8)
                    };
                    let r = channel();
                    let g = channel();
                    let b = channel();
                    let a = if hex.len() == 4 { channel() } else { Some(255) };
                    r.zip(g)
                        .zip(b)
                        .zip(a)
                        .map(|(((r, g), b), a)| Color::rgba(r, g, b, a))
                        .ok_or_else(|| ParseColorError(input.to_owned()))
                }
                6 | 8 => {
                    let r = byte(&hex[0..2]);
                    let g = byte(&hex[2..4]);
                    let b = byte(&hex[4..6]);
                    let a = if hex.len() == 8 {
                        byte(&hex[6..8])
                    } else {
                        Some(255)
                    };
                    r.zip(g)
                        .zip(b)
                        .zip(a)
                        .map(|(((r, g), b), a)| Color::rgba(r, g, b, a))
                        .ok_or_else(|| ParseColorError(input.to_owned()))
                }
                _ => Err(ParseColorError(input.to_owned())),
            };
        }
        match input.to_ascii_lowercase().as_str() {
            "transparent" => Ok(Color::TRANSPARENT),
            "black" => Ok(Color::BLACK),
            "white" => Ok(Color::WHITE),
            _ => Err(ParseColorError(input.to_owned())),
        }
    }
}

impl TryFrom<&str> for Color {
    type Error = ParseColorError;
    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<String> for Color {
    type Error = ParseColorError;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl TryFrom<&String> for Color {
    type Error = ParseColorError;
    fn try_from(value: &String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argb_roundtrip() {
        let c = Color::rgba(0x12, 0x34, 0x56, 0x78);
        assert_eq!(Color::from_argb(c.to_argb()), c);
        assert_eq!(Color::from_argb(0xFF00FF00), Color::rgb(0, 255, 0));
    }

    #[test]
    fn lerp_endpoints() {
        let a = Color::BLACK;
        let b = Color::WHITE;
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
        assert_eq!(a.lerp(b, 0.5), Color::rgb(128, 128, 128));
    }

    #[test]
    fn lerp_clamps_t() {
        let a = Color::BLACK;
        let b = Color::WHITE;
        assert_eq!(a.lerp(b, -1.0), a);
        assert_eq!(a.lerp(b, 2.0), b);
    }

    #[test]
    fn argb_channel_layout() {
        let c = Color::from_argb(0x8899AABB);
        assert_eq!((c.a, c.r, c.g, c.b), (0x88, 0x99, 0xAA, 0xBB));
        assert_eq!(Color::rgba(1, 2, 3, 4).to_argb(), 0x04010203);
    }

    #[test]
    fn consts_and_predicates() {
        assert_eq!(Color::TRANSPARENT, Color::rgba(0, 0, 0, 0));
        assert_eq!(Color::BLACK, Color::rgb(0, 0, 0));
        assert_eq!(Color::WHITE, Color::rgb(255, 255, 255));
        assert!(Color::BLACK.is_opaque());
        assert!(!Color::BLACK.is_transparent());
        assert!(Color::TRANSPARENT.is_transparent());
        assert!(!Color::TRANSPARENT.is_opaque());
        assert_eq!(Color::WHITE.with_alpha(0), Color::rgba(255, 255, 255, 0));
    }

    #[test]
    fn to_f32_straight_range() {
        assert_eq!(Color::WHITE.to_f32_straight(), [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(Color::TRANSPARENT.to_f32_straight(), [0.0, 0.0, 0.0, 0.0]);
        let [r, ..] = Color::rgb(128, 0, 0).to_f32_straight();
        assert!((r - 128.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn hash_and_default() {
        use std::collections::HashSet;
        let mut s = HashSet::new();
        s.insert(Color::BLACK);
        assert!(s.contains(&Color::rgb(0, 0, 0)));
        assert_eq!(Color::default(), Color::TRANSPARENT);
    }

    #[test]
    fn parses_css_strings() {
        assert_eq!(Color::parse("#123"), Ok(Color::rgb(0x11, 0x22, 0x33)));
        assert_eq!(
            Color::parse("#1234"),
            Ok(Color::rgba(0x11, 0x22, 0x33, 0x44))
        );
        assert_eq!(Color::parse("#102030"), Ok(Color::rgb(0x10, 0x20, 0x30)));
        assert_eq!(Color::parse("WHITE"), Ok(Color::WHITE));
        assert!(Color::parse("#12").is_err());
    }
}
