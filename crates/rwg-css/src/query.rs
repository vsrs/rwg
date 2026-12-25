//! `@media` and `@container` conditions (ADR-0114): one evaluator for both.
//!
//! ```text
//! list      := query ( ',' query )*            -- any
//! query     := 'not'? 'only'? alt ( 'or' alt )*
//! alt       := term ( 'and' term )*
//! term      := media-type | '(' feature ')'
//! feature   := name ':' value                  -- min- / max- prefixes too
//!            | name                            -- boolean context
//!            | name op value | value op name | value op name op value
//! op        := '<' | '<=' | '>' | '>=' | '='
//! ```
//!
//! Lengths take any CSS length unit: `em` / `rem` are the initial font size
//! (16px, as Media Queries define them), `vw` / `vh` the viewport. Anything
//! this doesn't know - a feature, a value, a media type - is **false**, as
//! the specs say of an unknown feature: a rule meant for a capability rwg
//! doesn't have stays off.

use crate::cascade::MediaContext;
use rwg_value::names::ident;

/// What a condition is evaluated against: the size being queried (the
/// viewport for `@media`, the container's box for `@container`) and, for
/// `@media`, the rest of the environment.
pub(crate) struct QueryEnv<'a> {
    pub(crate) w: f32,
    pub(crate) h: f32,
    /// `None` for a container query: media features are false there
    pub(crate) media: Option<&'a MediaContext>,
}

/// The font size `em` / `rem` mean in a condition.
const QUERY_EM: f32 = 16.0;

/// A comma-separated condition list: any of them.
pub(crate) fn eval_list(list: &str, env: &QueryEnv<'_>) -> bool {
    list.split(',').any(|q| eval_query(q.trim(), env))
}

fn eval_query(q: &str, env: &QueryEnv<'_>) -> bool {
    if q.is_empty() {
        return true;
    }
    let lower = q.to_ascii_lowercase();
    let (negate, rest) = match lower.strip_prefix("not ") {
        Some(r) => (true, r.trim_start()),
        None => (false, lower.as_str()),
    };
    let rest = rest.strip_prefix("only ").unwrap_or(rest).trim();
    let result = rest
        .split(" or ")
        .any(|alt| alt.split(" and ").all(|t| eval_term(t.trim(), env)));
    result ^ negate
}

fn eval_term(t: &str, env: &QueryEnv<'_>) -> bool {
    match t {
        "" | "all" => return true,
        "screen" => return env.media.is_some(),
        _ => {}
    }
    let Some(inner) = t.strip_prefix('(').and_then(|t| t.strip_suffix(')')) else {
        return false; // `print`, `speech`, an unknown media type
    };
    let inner = inner.trim();
    if let Some(rest) = inner.strip_prefix("not ") {
        return !eval_term(rest.trim(), env);
    }
    if let Some((name, value)) = inner.split_once(':') {
        return eval_feature(name.trim(), value.trim(), env);
    }
    if inner.contains(['<', '>', '=']) {
        return eval_range(inner, env);
    }
    eval_boolean(inner, env)
}

/// `name: value`, with `min-` / `max-` for the numeric features.
fn eval_feature(name: &str, value: &str, env: &QueryEnv<'_>) -> bool {
    if let Some(n) = name.strip_prefix("min-") {
        return compare(n, value, env, |a, b| a >= b);
    }
    if let Some(n) = name.strip_prefix("max-") {
        return compare(n, value, env, |a, b| a <= b);
    }
    if numeric(name) {
        return compare(name, value, env, |a, b| (a - b).abs() < 0.01);
    }
    let Some(m) = env.media else {
        // a container query: `orientation` is the one discrete feature
        return name == "orientation" && orientation(env) == value;
    };
    match name {
        "orientation" => orientation(env) == value,
        "prefers-color-scheme" => value == if m.dark { ident::DARK } else { "light" },
        "prefers-reduced-motion" => {
            value
                == if m.reduced_motion {
                    "reduce"
                } else {
                    "no-preference"
                }
        }
        ident::HOVER | "any-hover" => value == if m.hover { ident::HOVER } else { ident::NONE },
        "pointer" | "any-pointer" => value == if m.fine_pointer { "fine" } else { "coarse" },
        // no high-contrast / forced-colours model: the default answers
        "prefers-contrast" => value == "no-preference",
        "forced-colors" => value == ident::NONE,
        _ => false,
    }
}

/// A feature alone: true unless its value is "none" / zero.
fn eval_boolean(name: &str, env: &QueryEnv<'_>) -> bool {
    if numeric(name) {
        return feature_value(name, env).is_some_and(|v| v != 0.0);
    }
    match (name, env.media) {
        ("orientation", _) => true,
        (ident::HOVER | "any-hover", Some(m)) => m.hover,
        ("pointer" | "any-pointer", Some(_)) => true,
        ("prefers-reduced-motion", Some(m)) => m.reduced_motion,
        ("prefers-color-scheme", Some(_)) => true,
        _ => false,
    }
}

/// `width >= 600px`, `600px <= width`, `400px < width <= 900px`.
fn eval_range(src: &str, env: &QueryEnv<'_>) -> bool {
    let (parts, ops) = split_range(src);
    let holds = |a: &str, op: &'static str, b: &str| -> bool {
        // `a op b`, with one side the feature
        let (name, value, op) = if numeric(a.trim()) {
            (a.trim(), b, op)
        } else {
            (b.trim(), a, flip(op))
        };
        compare(name, value, env, |f, v| match op {
            "<" => f < v,
            "<=" => f <= v,
            ">" => f > v,
            ">=" => f >= v,
            "=" => (f - v).abs() < 0.01,
            _ => false,
        })
    };
    match (parts.as_slice(), ops.as_slice()) {
        ([a, b], [op]) => holds(a, op, b),
        ([a, name, b], [op1, op2]) => holds(a, op1, name) && holds(name, op2, b),
        _ => false,
    }
}

/// `a <= b < c` -> (`["a", "b", "c"]`, `["<=", "<"]`).
/// A range has at most three parts and two operators: kept off the heap
/// (ADR-0128); a longer one spills and is then rejected.
fn split_range(
    src: &str,
) -> (
    smallvec::SmallVec<[&str; 3]>,
    smallvec::SmallVec<[&'static str; 2]>,
) {
    let (mut parts, mut ops) = (smallvec::SmallVec::new(), smallvec::SmallVec::new());
    let bytes = src.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        let op: Option<&'static str> = match (bytes[i], bytes.get(i + 1)) {
            (b'<', Some(b'=')) => Some("<="),
            (b'>', Some(b'=')) => Some(">="),
            (b'<', _) => Some("<"),
            (b'>', _) => Some(">"),
            (b'=', _) => Some("="),
            _ => None,
        };
        match op {
            Some(op) => {
                parts.push(&src[start..i]);
                ops.push(op);
                i += op.len();
                start = i;
            }
            None => i += 1,
        }
    }
    parts.push(&src[start..]);
    (parts, ops)
}

fn flip(op: &str) -> &'static str {
    match op {
        "<" => ">",
        "<=" => ">=",
        ">" => "<",
        ">=" => "<=",
        _ => "=",
    }
}

/// The features compared as numbers.
fn numeric(name: &str) -> bool {
    matches!(
        name,
        ident::WIDTH | ident::HEIGHT | "inline-size" | "block-size" | "aspect-ratio" | "resolution"
    )
}

/// The feature's value now, in px / a ratio / dppx.
fn feature_value(name: &str, env: &QueryEnv<'_>) -> Option<f32> {
    Some(match name {
        ident::WIDTH | "inline-size" => env.w,
        ident::HEIGHT | "block-size" => env.h,
        "aspect-ratio" => {
            if env.h <= 0.0 {
                return None;
            }
            env.w / env.h
        }
        "resolution" => env.media?.device_pixel_ratio,
        _ => return None,
    })
}

/// `feature` against `value` with `cmp(feature, value)`; false when either
/// is unknown or the value doesn't parse.
fn compare(name: &str, value: &str, env: &QueryEnv<'_>, cmp: impl Fn(f32, f32) -> bool) -> bool {
    let Some(f) = feature_value(name, env) else {
        return false;
    };
    let v = match name {
        "aspect-ratio" => ratio(value),
        "resolution" => resolution(value),
        _ => length(value, env),
    };
    v.is_some_and(|v| cmp(f, v))
}

fn orientation(env: &QueryEnv<'_>) -> &'static str {
    if env.w >= env.h {
        "landscape"
    } else {
        "portrait"
    }
}

/// A length in px: any CSS length unit, `em` / `rem` at 16px, `vw` / `vh`
/// of the viewport; `0` alone.
fn length(value: &str, env: &QueryEnv<'_>) -> Option<f32> {
    use crate::tokenizer::{Token, tokenize};
    use crate::values::LengthValue as L;
    let toks = tokenize(value.trim());
    let tok = toks.iter().find(|t| !matches!(t, Token::Whitespace))?;
    let (v, unit) = match tok {
        Token::Dimension { value, unit } => (*value as f32, unit.to_string()),
        Token::Number { value, .. } if *value == 0.0 => return Some(0.0),
        _ => return None,
    };
    let viewport = env
        .media
        .map_or((env.w, env.h), |m| (m.viewport_w, m.viewport_h));
    Some(match crate::values::length_of(v, &unit)? {
        L::Dip(px) => px,
        L::Em(x) | L::Rem(x) => x * QUERY_EM,
        L::Vw(x) => x * viewport.0 / 100.0,
        L::Vh(x) => x * viewport.1 / 100.0,
        L::Vmin(x) => x * viewport.0.min(viewport.1) / 100.0,
        L::Vmax(x) => x * viewport.0.max(viewport.1) / 100.0,
        _ => return None,
    })
}

/// `16/9`, `16 / 9` or a number.
fn ratio(value: &str) -> Option<f32> {
    match value.split_once('/') {
        Some((a, b)) => {
            let (a, b): (f32, f32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
            (b > 0.0).then_some(a / b)
        }
        None => value.trim().parse().ok(),
    }
}

/// `2dppx`, `192dpi`, `75dpcm`, `2x` -> dppx.
fn resolution(input: &str) -> Option<f32> {
    let input = input.trim().to_ascii_lowercase();
    if let Some(v) = input.strip_suffix("dppx") {
        return v.trim().parse().ok();
    }
    if let Some(v) = input.strip_suffix("dpi") {
        return v.trim().parse::<f32>().ok().map(|dpi| dpi / 96.0);
    }
    if let Some(v) = input.strip_suffix("dpcm") {
        return v.trim().parse::<f32>().ok().map(|dpcm| dpcm * 2.54 / 96.0);
    }
    if let Some(v) = input.strip_suffix('x') {
        return v.trim().parse().ok();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(cx: &MediaContext, q: &str) -> bool {
        eval_list(
            q,
            &QueryEnv {
                w: cx.viewport_w,
                h: cx.viewport_h,
                media: Some(cx),
            },
        )
    }

    fn container(w: f32, h: f32, q: &str) -> bool {
        eval_list(q, &QueryEnv { w, h, media: None })
    }

    fn cx() -> MediaContext {
        MediaContext {
            viewport_w: 800.0,
            viewport_h: 600.0,
            device_pixel_ratio: 2.0,
            ..Default::default()
        }
    }

    #[test]
    fn lengths_take_any_unit() {
        let cx = cx();
        assert!(media(&cx, "(min-width: 600px)"));
        assert!(media(&cx, "(min-width: 40em)"), "640px");
        assert!(!media(&cx, "(min-width: 60em)"), "960px");
        assert!(media(&cx, "(max-width: 50rem)"), "800px");
        assert!(media(&cx, "(min-width: 6in)"), "576px");
        assert!(media(&cx, "(max-height: 100vh)"));
        assert!(
            !media(&cx, "(min-width: 40furlongs)"),
            "an unknown unit is false"
        );
        assert!(!media(&cx, "(min-width: wide)"));
    }

    #[test]
    fn unknown_is_false() {
        let cx = cx();
        assert!(!media(&cx, "(frobnicate: yes)"));
        assert!(!media(&cx, "(frobnicate)"));
        assert!(!media(&cx, "print"));
        assert!(!media(&cx, "tv"));
        assert!(!media(&cx, "(color-gamut: p3)"));
        assert!(media(&cx, "not print"));
        assert!(media(&cx, "only screen and (min-width: 600px)"));
    }

    #[test]
    fn environment_features() {
        let mut cx = cx();
        assert!(media(&cx, "(prefers-reduced-motion: no-preference)"));
        assert!(!media(&cx, "(prefers-reduced-motion: reduce)"));
        assert!(!media(&cx, "(prefers-reduced-motion)"));
        cx.reduced_motion = true;
        assert!(media(&cx, "(prefers-reduced-motion: reduce)"));
        assert!(media(&cx, "(prefers-reduced-motion)"));
        assert!(media(&cx, "(hover: hover)") && media(&cx, "(hover)"));
        assert!(media(&cx, "(pointer: fine)") && !media(&cx, "(pointer: coarse)"));
        cx.hover = false;
        cx.fine_pointer = false;
        assert!(media(&cx, "(hover: none)") && !media(&cx, "(hover)"));
        assert!(media(&cx, "(any-pointer: coarse)"));
        assert!(media(&cx, "(prefers-color-scheme: light)"));
        cx.dark = true;
        assert!(media(&cx, "(prefers-color-scheme: dark)"));
        assert!(media(&cx, "(prefers-contrast: no-preference)"));
        assert!(media(&cx, "(forced-colors: none)"));
        assert!(media(&cx, "(orientation: landscape)"));
        assert!(media(&cx, "(min-resolution: 2x)") && media(&cx, "(resolution: 192dpi)"));
        assert!(media(&cx, "(min-aspect-ratio: 4/3)") && !media(&cx, "(min-aspect-ratio: 16/9)"));
    }

    #[test]
    fn range_syntax_and_or() {
        let cx = cx();
        assert!(media(&cx, "(width >= 600px)"));
        assert!(!media(&cx, "(width > 800px)"));
        assert!(media(&cx, "(600px <= width)"));
        assert!(media(&cx, "(400px < width <= 800px)"));
        assert!(!media(&cx, "(400px < width < 800px)"));
        assert!(media(&cx, "(width >= 50em)"));
        assert!(media(&cx, "(aspect-ratio > 1)"));
        assert!(media(&cx, "(max-width: 300px) or (orientation: landscape)"));
        assert!(media(&cx, "(not (hover: none))"));
    }

    #[test]
    fn container_conditions() {
        assert!(container(400.0, 100.0, "(min-width: 300px)"));
        assert!(container(400.0, 100.0, "(width > 20em)"), "320px");
        assert!(container(400.0, 100.0, "(inline-size >= 400px)"));
        assert!(!container(400.0, 100.0, "(block-size > 100px)"));
        assert!(container(400.0, 100.0, "(orientation: landscape)"));
        assert!(
            !container(400.0, 100.0, "(hover: hover)"),
            "no media features"
        );
        assert!(!container(400.0, 100.0, "style(--x: 1)"));
    }
}
