//! `box-shadow` as typed shadows (ADR-0095): parsed here for paint and
//! transitions alike, and interpolated shadow by shadow.

use rwg_value::Color;
use rwg_value::names::ident;

use crate::tokenizer::{Token, tokenize};
use crate::values::ValueParser;

/// One shadow. Lengths in px; a length paint can't resolve (`em`, `%`)
/// counts as 0, as paint has always done.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoxShadow {
    pub x: f32,
    pub y: f32,
    /// >= 0
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub inset: bool,
}

/// A shadow with no colour: half-transparent black, rwg's long-standing
/// default (CSS says `currentColor`).
pub const DEFAULT_SHADOW_COLOR: Color = Color::rgba(0, 0, 0, 128);

/// The comma list; `none` -> empty. A shadow with fewer than two lengths
/// makes the whole value invalid (`None`).
pub fn parse(src: &str) -> Option<Vec<BoxShadow>> {
    let src = src.trim();
    if src.eq_ignore_ascii_case(ident::NONE) {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for item in split_top_level(src) {
        out.push(one(item.trim())?);
    }
    (!out.is_empty()).then_some(out)
}

/// Split at commas outside parentheses (`rgb(...)` has its own).
fn split_top_level(src: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (i, ch) in src.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&src[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&src[start..]);
    out
}

fn one(src: &str) -> Option<BoxShadow> {
    let toks = tokenize(src);
    let mut p = ValueParser::new(&toks);
    let mut inset = false;
    let mut nums: Vec<f32> = Vec::new();
    let mut color = None;
    loop {
        p.skip_ws();
        if p.at_end() {
            break;
        }
        if p.try_keyword("inset") {
            inset = true;
            continue;
        }
        if let Some(c) = p.try_color() {
            color = Some(c);
            continue;
        }
        if let Some(l) = p.try_length() {
            nums.push(match l {
                crate::values::LengthValue::Dip(v) => v,
                _ => 0.0,
            });
            continue;
        }
        if matches!(p.peek(), Some(Token::Eof)) {
            break;
        }
        return None;
    }
    if nums.len() < 2 || nums.len() > 4 {
        return None;
    }
    Some(BoxShadow {
        x: nums[0],
        y: nums[1],
        blur: nums.get(2).copied().unwrap_or(0.0).max(0.0),
        spread: nums.get(3).copied().unwrap_or(0.0),
        color: color.unwrap_or(DEFAULT_SHADOW_COLOR),
        inset,
    })
}

/// The list as CSS text (`none` when empty).
pub fn to_css(list: &[BoxShadow]) -> String {
    if list.is_empty() {
        return ident::NONE.to_string();
    }
    list.iter()
        .map(|s| {
            let c = s.color;
            format!(
                "{}{}px {}px {}px {}px rgba({}, {}, {}, {})",
                if s.inset { "inset " } else { "" },
                s.x,
                s.y,
                s.blur,
                s.spread,
                c.r,
                c.g,
                c.b,
                c.a as f32 / 255.0
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `from` -> `to` at eased progress `p`, shadow by shadow (CSS
/// Backgrounds 3): the shorter list is padded with transparent zero
/// shadows. `None` when a pair disagrees on `inset` - then the value
/// can't animate and changes at once.
pub fn interpolate(
    from: &[BoxShadow],
    to: &[BoxShadow],
    p: f32,
    mix: impl Fn(Color, Color, f32) -> Color,
) -> Option<Vec<BoxShadow>> {
    let n = from.len().max(to.len());
    let blank = |like: Option<&BoxShadow>| BoxShadow {
        x: 0.0,
        y: 0.0,
        blur: 0.0,
        spread: 0.0,
        color: Color::TRANSPARENT,
        inset: like.is_some_and(|s| s.inset),
    };
    let lerp = |a: f32, b: f32| a + (b - a) * p;
    (0..n)
        .map(|i| {
            let a = from.get(i).copied().unwrap_or_else(|| blank(to.get(i)));
            let b = to.get(i).copied().unwrap_or_else(|| blank(from.get(i)));
            (a.inset == b.inset).then(|| BoxShadow {
                x: lerp(a.x, b.x),
                y: lerp(a.y, b.y),
                blur: lerp(a.blur, b.blur).max(0.0),
                spread: lerp(a.spread, b.spread),
                color: mix(a.color, b.color, p),
                inset: a.inset,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain_mix(a: Color, b: Color, p: f32) -> Color {
        let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * p).round() as u8;
        Color::rgba(l(a.r, b.r), l(a.g, b.g), l(a.b, b.b), l(a.a, b.a))
    }

    #[test]
    fn parses_lists_and_round_trips() {
        let l = parse("0 2px 4px rgba(0,0,0,0.5), inset 1px 1px red").unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].x, l[0].y, l[0].blur), (0.0, 2.0, 4.0));
        assert!(l[1].inset);
        assert_eq!(l[1].color, Color::rgb(255, 0, 0));
        assert_eq!(parse("none").unwrap(), []);
        assert_eq!(parse("2px 3px").unwrap()[0].color, DEFAULT_SHADOW_COLOR);
        assert!(parse("2px").is_none());
        let back = parse(&to_css(&l)).unwrap();
        assert!(back[1].inset);
        assert_eq!((back[0].y, back[0].blur), (2.0, 4.0));
    }

    #[test]
    fn interpolates_and_pads() {
        let a = parse("0 0 0 black").unwrap();
        let b = parse("10px 20px 30px black, 4px 4px red").unwrap();
        let mid = interpolate(&a, &b, 0.5, plain_mix).unwrap();
        assert_eq!((mid[0].x, mid[0].y, mid[0].blur), (5.0, 10.0, 15.0));
        assert_eq!(
            (mid[1].x, mid[1].y),
            (2.0, 2.0),
            "padded with a zero shadow"
        );
        assert_eq!(mid[1].color.a, 128, "fading in");
        // inset vs outset: can't animate
        let c = parse("inset 0 0 4px black").unwrap();
        assert!(interpolate(&a, &c, 0.5, plain_mix).is_none());
        // none -> a shadow: grows from nothing
        let mid = interpolate(&[], &parse("8px 8px black").unwrap(), 0.25, plain_mix).unwrap();
        assert_eq!(mid[0].x, 2.0);
    }
}
