//! `transition` (CSS Transitions) and the timing functions it shares with
//! `animation` (CSS Easing) - ADR-0093.
//!
//! [`Easing`] maps an input progress `0..=1` to an output progress:
//! - the CSS curves - `linear`, `ease`, `ease-in` / `-out` / `-in-out`,
//!   `cubic-bezier()`, `steps()` / `step-start` / `step-end`, and
//!   `linear()` with points;
//! - the Penner curves as an rwg extension (`quad-in`, `cubic-out`,
//!   `elastic-in-out`, `bounce-out`, ...).
//!
//! [`TransitionStyle`] is the computed `transition-*` lists. The engine
//! decides what to start; this module only parses and evaluates.

use byteyarn::Yarn;
use rwg_value::names::ident;

use crate::tokenizer::{Token, tokenize};

/// A timing function (CSS Easing).
#[derive(Clone, Debug, PartialEq)]
pub enum Easing {
    Linear,
    /// `cubic-bezier(x1, y1, x2, y2)`; the keywords `ease*` are these too
    CubicBezier(f32, f32, f32, f32),
    /// `steps(n, position)`, `step-start`, `step-end`
    Steps(u32, StepPosition),
    /// `linear(...)` with points: `(output, input)` pairs, inputs filled in
    /// and non-decreasing
    Points(Vec<(f32, f32)>),
    /// an rwg extension: `quad-in`, `cubic-out`, `elastic-in-out`, ...
    Penner(PennerCurve, PennerMode),
}

/// Where `steps()` jumps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepPosition {
    /// `jump-start` / `start`
    JumpStart,
    /// `jump-end` / `end` (the default)
    JumpEnd,
    JumpNone,
    JumpBoth,
}

/// The Penner families (rwg extension, ADR-0093).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PennerCurve {
    Quad,
    Cubic,
    Quart,
    Quint,
    Sine,
    Expo,
    Circ,
    Back,
    Elastic,
    Bounce,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PennerMode {
    In,
    Out,
    InOut,
}

impl Easing {
    /// `ease`, the initial `transition-timing-function`
    pub const EASE: Easing = Easing::CubicBezier(0.25, 0.1, 0.25, 1.0);
    pub const EASE_IN: Easing = Easing::CubicBezier(0.42, 0.0, 1.0, 1.0);
    pub const EASE_OUT: Easing = Easing::CubicBezier(0.0, 0.0, 0.58, 1.0);
    pub const EASE_IN_OUT: Easing = Easing::CubicBezier(0.42, 0.0, 0.58, 1.0);

    /// The output progress for input progress `t` (`0..=1`; outside that,
    /// curves that overshoot - `back`, `elastic`, a `cubic-bezier` with
    /// y outside `0..=1` - may return values outside it too).
    pub fn eval(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::CubicBezier(x1, y1, x2, y2) => cubic_bezier(*x1, *y1, *x2, *y2, t),
            Easing::Steps(n, pos) => steps(*n, *pos, t),
            Easing::Points(p) => points(p, t),
            Easing::Penner(c, m) => penner(*c, *m, t),
        }
    }

    /// Parse one timing function from `value` (all of it).
    pub fn parse(value: &str) -> Option<Easing> {
        let toks: Vec<Token> = tokenize(value)
            .into_iter()
            .filter(|t| !matches!(t, Token::Whitespace | Token::Eof))
            .collect();
        let (e, rest) = parse_easing(&toks)?;
        rest.is_empty().then_some(e)
    }
}

// --- curves -----------------------------------------------------------------

/// `cubic-bezier` from (0,0) through the control points to (1,1): solve
/// x(s) = t for the curve parameter `s` (Newton's method, then bisection
/// if it stalls), then return y(s).
fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 || t >= 1.0 {
        return t;
    }
    // polynomial coefficients: b(s) = ((a*s + b)*s + c)*s
    let (cx, cy) = (3.0 * x1 as f64, 3.0 * y1 as f64);
    let (bx, by) = (
        3.0 * (x2 as f64 - x1 as f64) - cx,
        3.0 * (y2 as f64 - y1 as f64) - cy,
    );
    let (ax, ay) = (1.0 - cx - bx, 1.0 - cy - by);
    let x_at = |s: f64| ((ax * s + bx) * s + cx) * s;
    let dx_at = |s: f64| (3.0 * ax * s + 2.0 * bx) * s + cx;
    let y_at = |s: f64| ((ay * s + by) * s + cy) * s;
    let t = t as f64;
    const EPS: f64 = 1e-7;
    let mut s = t;
    for _ in 0..8 {
        let err = x_at(s) - t;
        if err.abs() < EPS {
            return y_at(s) as f32;
        }
        let d = dx_at(s);
        if d.abs() < 1e-6 {
            break;
        }
        s -= err / d;
    }
    // bisection: x(s) is monotonic for x1, x2 in 0..=1
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    s = t;
    for _ in 0..64 {
        let x = x_at(s);
        if (x - t).abs() < EPS {
            break;
        }
        if x < t {
            lo = s;
        } else {
            hi = s;
        }
        s = (lo + hi) / 2.0;
    }
    y_at(s) as f32
}

/// CSS Easing's step function (the "before flag" case doesn't arise: the
/// engine never evaluates a transition in its delay).
fn steps(n: u32, pos: StepPosition, t: f32) -> f32 {
    let n = n.max(1) as f32;
    let jumps = match pos {
        StepPosition::JumpStart | StepPosition::JumpEnd => n,
        StepPosition::JumpNone => (n - 1.0).max(1.0),
        StepPosition::JumpBoth => n + 1.0,
    };
    let mut step = (t * n).floor();
    if matches!(pos, StepPosition::JumpStart | StepPosition::JumpBoth) {
        step += 1.0;
    }
    step.clamp(0.0, jumps) / jumps
}

/// `linear()` with points: piecewise linear through `(output, input)`.
fn points(p: &[(f32, f32)], t: f32) -> f32 {
    match p {
        [] => t,
        [(o, _)] => *o,
        _ => {
            // the last segment that starts at or before `t`
            let i = p[..p.len() - 1]
                .iter()
                .rposition(|&(_, x)| x <= t)
                .unwrap_or(0);
            let ((o0, x0), (o1, x1)) = (p[i], p[i + 1]);
            if x1 <= x0 {
                return o1;
            }
            o0 + (o1 - o0) * (t - x0) / (x1 - x0)
        }
    }
}

/// The Penner curves (the standard formulas, as easings.net lists them).
fn penner(c: PennerCurve, m: PennerMode, t: f32) -> f32 {
    let ease_in = |t: f32| -> f32 { penner_in(c, t) };
    match m {
        PennerMode::In => ease_in(t),
        PennerMode::Out => 1.0 - ease_in(1.0 - t),
        PennerMode::InOut => {
            if t < 0.5 {
                ease_in(2.0 * t) / 2.0
            } else {
                1.0 - ease_in(2.0 - 2.0 * t) / 2.0
            }
        }
    }
}

/// The `-in` form of each family; `-out` and `-in-out` are built from it.
fn penner_in(c: PennerCurve, t: f32) -> f32 {
    use std::f32::consts::PI;
    match c {
        PennerCurve::Quad => t * t,
        PennerCurve::Cubic => t * t * t,
        PennerCurve::Quart => t * t * t * t,
        PennerCurve::Quint => t * t * t * t * t,
        PennerCurve::Sine => 1.0 - (t * PI / 2.0).cos(),
        PennerCurve::Expo => {
            if t <= 0.0 {
                0.0
            } else {
                2f32.powf(10.0 * t - 10.0)
            }
        }
        PennerCurve::Circ => 1.0 - (1.0 - t * t).max(0.0).sqrt(),
        PennerCurve::Back => {
            const C1: f32 = 1.70158;
            (C1 + 1.0) * t * t * t - C1 * t * t
        }
        PennerCurve::Elastic => {
            if t <= 0.0 || t >= 1.0 {
                t
            } else {
                let c4 = 2.0 * PI / 3.0;
                -(2f32.powf(10.0 * t - 10.0)) * ((10.0 * t - 10.75) * c4).sin()
            }
        }
        PennerCurve::Bounce => 1.0 - bounce_out(1.0 - t),
    }
}

fn bounce_out(t: f32) -> f32 {
    const N1: f32 = 7.5625;
    const D1: f32 = 2.75;
    if t < 1.0 / D1 {
        N1 * t * t
    } else if t < 2.0 / D1 {
        let t = t - 1.5 / D1;
        N1 * t * t + 0.75
    } else if t < 2.5 / D1 {
        let t = t - 2.25 / D1;
        N1 * t * t + 0.9375
    } else {
        let t = t - 2.625 / D1;
        N1 * t * t + 0.984375
    }
}

// --- parsing ----------------------------------------------------------------

fn ident_easing(name: &str) -> Option<Easing> {
    Some(match name {
        "linear" => Easing::Linear,
        "ease" => Easing::EASE,
        "ease-in" => Easing::EASE_IN,
        "ease-out" => Easing::EASE_OUT,
        "ease-in-out" => Easing::EASE_IN_OUT,
        "step-start" => Easing::Steps(1, StepPosition::JumpStart),
        "step-end" => Easing::Steps(1, StepPosition::JumpEnd),
        _ => {
            let (curve, mode) = name.rsplit_once('-')?;
            let (curve, mode) = match (curve, mode) {
                (c, "out") if c.ends_with("-in") => (&c[..c.len() - 3], PennerMode::InOut),
                (c, "in") => (c, PennerMode::In),
                (c, "out") => (c, PennerMode::Out),
                _ => return None,
            };
            let curve = match curve {
                "quad" => PennerCurve::Quad,
                "cubic" => PennerCurve::Cubic,
                "quart" => PennerCurve::Quart,
                "quint" => PennerCurve::Quint,
                "sine" => PennerCurve::Sine,
                "expo" => PennerCurve::Expo,
                "circ" => PennerCurve::Circ,
                "back" => PennerCurve::Back,
                "elastic" => PennerCurve::Elastic,
                "bounce" => PennerCurve::Bounce,
                _ => return None,
            };
            Easing::Penner(curve, mode)
        }
    })
}

/// The tokens of one function call's arguments, split at top-level commas.
fn call_args<'a, 'i>(toks: &'a [Token<'i>]) -> Option<(Vec<&'a [Token<'i>]>, &'a [Token<'i>])> {
    let mut depth = 0usize;
    let mut args = Vec::new();
    let mut start = 0;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LParen => depth += 1,
            Token::RParen if depth == 0 => {
                args.push(&toks[start..i]);
                return Some((args, &toks[i + 1..]));
            }
            Token::RParen => depth -= 1,
            Token::Comma if depth == 0 => {
                args.push(&toks[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    None
}

fn number(toks: &[Token]) -> Option<f32> {
    match toks {
        [Token::Number { value, .. }] => Some(*value as f32),
        _ => None,
    }
}

/// One timing function at the start of `toks` (whitespace dropped) and
/// what follows it - for another shorthand that contains one (`animation`).
pub fn parse_easing_prefix<'a, 'i>(toks: &'a [Token<'i>]) -> Option<(Easing, &'a [Token<'i>])> {
    parse_easing(toks)
}

/// One timing function at the start of `toks` (no whitespace tokens), and
/// what follows it.
fn parse_easing<'a, 'i>(toks: &'a [Token<'i>]) -> Option<(Easing, &'a [Token<'i>])> {
    match toks.first()? {
        Token::Ident(name) => Some((ident_easing(&name.to_ascii_lowercase())?, &toks[1..])),
        Token::Function(name) => {
            let (args, rest) = call_args(&toks[1..])?;
            let e = match name.to_ascii_lowercase().as_str() {
                "cubic-bezier" => {
                    let [x1, y1, x2, y2] = args.as_slice() else {
                        return None;
                    };
                    let (x1, y1, x2, y2) = (number(x1)?, number(y1)?, number(x2)?, number(y2)?);
                    if !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) {
                        return None;
                    }
                    Easing::CubicBezier(x1, y1, x2, y2)
                }
                "steps" => {
                    let n = match args.first()? {
                        [Token::Number { value, int: true }] if *value >= 1.0 => *value as u32,
                        _ => return None,
                    };
                    let pos = match args.get(1) {
                        None => StepPosition::JumpEnd,
                        Some([Token::Ident(p)]) => match p.to_ascii_lowercase().as_str() {
                            "jump-start" | ident::START => StepPosition::JumpStart,
                            "jump-end" | ident::END => StepPosition::JumpEnd,
                            "jump-none" => StepPosition::JumpNone,
                            "jump-both" => StepPosition::JumpBoth,
                            _ => return None,
                        },
                        _ => return None,
                    };
                    if pos == StepPosition::JumpNone && n < 2 || args.len() > 2 {
                        return None;
                    }
                    Easing::Steps(n, pos)
                }
                "linear" => Easing::Points(fill_points(linear_points(&args)?)),
                _ => return None,
            };
            Some((e, rest))
        }
        _ => None,
    }
}

/// `linear(0, 0.25 75%, 1)`: each argument is an output and up to two
/// input percentages. Missing inputs: the first is 0%, the last 100%, the
/// others spread evenly between their neighbours; an input below an
/// earlier one is raised to it (CSS Easing 2).
fn linear_points(args: &[&[Token]]) -> Option<Vec<(f32, Option<f32>)>> {
    let mut pts: Vec<(f32, Option<f32>)> = Vec::new();
    for a in args {
        let mut out = None;
        // at most two input positions per point: no heap (ADR-0128)
        let mut ins: smallvec::SmallVec<[f32; 2]> = smallvec::SmallVec::new();
        for t in a.iter() {
            match t {
                Token::Number { value, .. } if out.is_none() => out = Some(*value as f32),
                Token::Percentage(p) => ins.push(*p as f32 / 100.0),
                _ => return None,
            }
        }
        let out = out?;
        match ins.as_slice() {
            [] => pts.push((out, None)),
            [x] => pts.push((out, Some(*x))),
            [x, y] => {
                pts.push((out, Some(*x)));
                pts.push((out, Some(*y)));
            }
            _ => return None,
        }
    }
    if pts.len() < 2 {
        return None;
    }
    Some(pts)
}

/// Fill in `linear()`'s missing inputs, once, at parse time.
fn fill_points(mut pts: Vec<(f32, Option<f32>)>) -> Vec<(f32, f32)> {
    let n = pts.len();
    if pts[0].1.is_none() {
        pts[0].1 = Some(0.0);
    }
    if pts[n - 1].1.is_none() {
        pts[n - 1].1 = Some(1.0);
    }
    // non-decreasing
    let mut max = f32::MIN;
    for p in pts.iter_mut() {
        if let Some(x) = p.1 {
            max = max.max(x);
            p.1 = Some(max);
        }
    }
    // spread the gaps evenly
    let mut i = 0;
    while i < n {
        if pts[i].1.is_some() {
            i += 1;
            continue;
        }
        let a = i - 1;
        let mut b = i;
        while pts[b].1.is_none() {
            b += 1;
        }
        let (xa, xb) = (pts[a].1.unwrap(), pts[b].1.unwrap());
        for (k, p) in pts.iter_mut().enumerate().take(b).skip(i) {
            p.1 = Some(xa + (xb - xa) * (k - a) as f32 / (b - a) as f32);
        }
        i = b;
    }
    pts.into_iter().map(|(o, x)| (o, x.unwrap())).collect()
}

/// `<time>`: `s` or `ms`, in milliseconds.
fn time_ms(t: &Token) -> Option<f32> {
    match t {
        Token::Dimension { value, unit } => match unit.to_ascii_lowercase().as_str() {
            ident::S => Some(*value as f32 * 1000.0),
            ident::MS => Some(*value as f32),
            _ => None,
        },
        _ => None,
    }
}

// --- the transition lists ------------------------------------------------------

/// One entry of `transition-property`.
#[derive(Clone, Debug, PartialEq)]
pub enum TransitionProperty {
    All,
    /// a property name, lowercased (one rwg doesn't animate is kept and
    /// ignored, as in browsers)
    Named(Yarn),
}

/// The computed `transition-*` lists (ADR-0093). The entries line up by
/// index with `property`; the other lists repeat cyclically to its length
/// ([`TransitionStyle::get`]).
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionStyle {
    /// empty = `none`
    pub property: Vec<TransitionProperty>,
    /// ms, >= 0
    pub duration: Vec<f32>,
    /// ms, may be negative (starts part-way in)
    pub delay: Vec<f32>,
    pub timing: Vec<Easing>,
    /// `transition-behavior: allow-discrete`
    pub allow_discrete: Vec<bool>,
}

impl Default for TransitionStyle {
    /// The initial values: `all 0s ease 0s normal` - no visible transition.
    fn default() -> Self {
        TransitionStyle {
            property: vec![TransitionProperty::All],
            duration: vec![0.0],
            delay: vec![0.0],
            timing: vec![Easing::EASE],
            allow_discrete: vec![false],
        }
    }
}

/// One transition's parameters, as [`TransitionStyle::get`] resolves them.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionParams<'a> {
    pub duration: f32,
    pub delay: f32,
    pub timing: &'a Easing,
    pub allow_discrete: bool,
}

impl TransitionStyle {
    /// The parameters for property `name`: the **last** entry naming it (or
    /// `all`) wins, as in CSS. `None` when nothing lists it, or when its
    /// combined duration (`max(duration, 0) + delay`) isn't positive -
    /// such a change applies at once.
    pub fn get(&self, name: &str) -> Option<TransitionParams<'_>> {
        self.get_for(&[name])
    }

    /// [`get`](Self::get) for a longhand that several names select - its
    /// own and its shorthands' (`border-top-color`, `border-color`,
    /// `border`): the last entry naming any of them wins.
    pub fn get_for(&self, names: &[&str]) -> Option<TransitionParams<'_>> {
        let i = self.property.iter().rposition(|p| match p {
            TransitionProperty::All => true,
            TransitionProperty::Named(n) => names.contains(&&**n),
        })?;
        let at = |len: usize| i % len.max(1);
        let duration = self
            .duration
            .get(at(self.duration.len()))
            .copied()
            .unwrap_or(0.0);
        let delay = self.delay.get(at(self.delay.len())).copied().unwrap_or(0.0);
        if duration.max(0.0) + delay <= 0.0 {
            return None;
        }
        Some(TransitionParams {
            duration,
            delay,
            timing: self
                .timing
                .get(at(self.timing.len()))
                .unwrap_or(&Easing::EASE),
            allow_discrete: self
                .allow_discrete
                .get(at(self.allow_discrete.len()))
                .copied()
                .unwrap_or(false),
        })
    }

    /// Whether any listed property could transition at all (some duration
    /// or delay is positive) - the engine's cheap first check.
    pub fn any(&self) -> bool {
        !self.property.is_empty()
            && (self.duration.iter().any(|d| *d > 0.0) || self.delay.iter().any(|d| *d > 0.0))
    }
}

/// Split `toks` (whitespace dropped) at top-level commas.
fn comma_list<'a, 'i>(toks: &'a [Token<'i>]) -> Vec<&'a [Token<'i>]> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, t) in toks.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LParen => depth += 1,
            Token::RParen => depth = depth.saturating_sub(1),
            Token::Comma if depth == 0 => {
                out.push(&toks[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&toks[start..]);
    out
}

fn significant(value: &str) -> Vec<Token<'_>> {
    tokenize(value)
        .into_iter()
        .filter(|t| !matches!(t, Token::Whitespace | Token::Eof))
        .collect()
}

/// `transition-property`: `none` | a comma list of `all` / names.
pub fn parse_property_list(value: &str) -> Option<Vec<TransitionProperty>> {
    let toks = significant(value);
    let items = comma_list(&toks);
    if let [[Token::Ident(n)]] = items.as_slice()
        && n.eq_ignore_ascii_case(ident::NONE)
    {
        return Some(Vec::new());
    }
    items
        .iter()
        .map(|item| match item {
            [Token::Ident(n)] => property_of(n),
            _ => None,
        })
        .collect()
}

fn property_of(n: &str) -> Option<TransitionProperty> {
    let n = n.to_ascii_lowercase();
    match n.as_str() {
        "all" => Some(TransitionProperty::All),
        ident::NONE | "initial" | "inherit" | "unset" | ident::DEFAULT => None,
        _ => Some(TransitionProperty::Named(Yarn::from_string(n))),
    }
}

/// `transition-duration` / `transition-delay`: a comma list of times (ms).
/// A negative duration is invalid; a negative delay isn't.
pub fn parse_time_list(value: &str, allow_negative: bool) -> Option<Vec<f32>> {
    let toks = significant(value);
    comma_list(&toks)
        .iter()
        .map(|item| match item {
            [t] => time_ms(t).filter(|ms| allow_negative || *ms >= 0.0),
            _ => None,
        })
        .collect()
}

/// `transition-timing-function`: a comma list of timing functions.
pub fn parse_easing_list(value: &str) -> Option<Vec<Easing>> {
    let toks = significant(value);
    comma_list(&toks)
        .iter()
        .map(|item| match parse_easing(item)? {
            (e, []) => Some(e),
            _ => None,
        })
        .collect()
}

/// `transition-behavior`: a comma list of `normal` / `allow-discrete`.
pub fn parse_behavior_list(value: &str) -> Option<Vec<bool>> {
    let toks = significant(value);
    comma_list(&toks)
        .iter()
        .map(|item| match item {
            [Token::Ident(n)] => match n.to_ascii_lowercase().as_str() {
                "normal" => Some(false),
                "allow-discrete" => Some(true),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The `transition` shorthand: a comma list of
/// `[ none | <property> ] || <duration> || <easing> || <delay> || <behavior>`.
/// `none` may only appear in a single-item list.
pub fn parse_shorthand(value: &str) -> Option<TransitionStyle> {
    let toks = significant(value);
    let items = comma_list(&toks);
    let mut st = TransitionStyle {
        property: Vec::new(),
        duration: Vec::new(),
        delay: Vec::new(),
        timing: Vec::new(),
        allow_discrete: Vec::new(),
    };
    let single = items.len() == 1;
    for item in items {
        let (mut prop, mut dur, mut delay, mut timing, mut discrete) =
            (None, None, None, None, None);
        let mut none = false;
        let mut rest = item;
        while let Some(t) = rest.first() {
            if let Some(ms) = time_ms(t) {
                if dur.is_none() {
                    if ms < 0.0 {
                        return None;
                    }
                    dur = Some(ms);
                } else if delay.is_none() {
                    delay = Some(ms);
                } else {
                    return None;
                }
                rest = &rest[1..];
                continue;
            }
            if timing.is_none()
                && let Some((e, after)) = parse_easing(rest)
            {
                timing = Some(e);
                rest = after;
                continue;
            }
            match t {
                Token::Ident(n) => {
                    let l = n.to_ascii_lowercase();
                    if (l == "normal" || l == "allow-discrete") && discrete.is_none() {
                        discrete = Some(l == "allow-discrete");
                    } else if l == ident::NONE && prop.is_none() && !none {
                        none = true;
                    } else if prop.is_none() && !none {
                        prop = Some(property_of(&l)?);
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
            rest = &rest[1..];
        }
        if none && !single {
            return None;
        }
        if !none {
            st.property.push(prop.unwrap_or(TransitionProperty::All));
        }
        st.duration.push(dur.unwrap_or(0.0));
        st.delay.push(delay.unwrap_or(0.0));
        st.timing.push(timing.unwrap_or(Easing::EASE));
        st.allow_discrete.push(discrete.unwrap_or(false));
    }
    Some(st)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn css_keywords_and_cubic_bezier() {
        let ease = Easing::parse("ease").unwrap();
        assert_eq!(ease, Easing::EASE);
        assert!(close(ease.eval(0.0), 0.0) && close(ease.eval(1.0), 1.0));
        // reference values of `ease` (cubic-bezier(.25,.1,.25,1))
        assert!(close(ease.eval(0.25), 0.4094), "{}", ease.eval(0.25));
        assert!(close(ease.eval(0.5), 0.8024), "{}", ease.eval(0.5));
        assert!(close(Easing::EASE_IN_OUT.eval(0.5), 0.5));
        assert!(close(Easing::Linear.eval(0.3), 0.3));
        // overshoot is kept
        let back = Easing::parse("cubic-bezier(0.5, -0.5, 0.5, 1.5)").unwrap();
        assert!(back.eval(0.1) < 0.0);
        // x outside 0..=1 is invalid
        assert_eq!(Easing::parse("cubic-bezier(1.2, 0, 0.5, 1)"), None);
    }

    #[test]
    fn steps_follow_css_easing() {
        let s = |v: &str, t: f32| Easing::parse(v).unwrap().eval(t);
        assert_eq!(s("steps(4)", 0.0), 0.0);
        assert_eq!(s("steps(4)", 0.3), 0.25);
        assert_eq!(s("steps(4)", 1.0), 1.0);
        assert_eq!(s("steps(4, jump-start)", 0.0), 0.25);
        assert_eq!(s("step-start", 0.5), 1.0);
        assert_eq!(s("step-end", 0.5), 0.0);
        assert_eq!(s("steps(3, jump-none)", 0.5), 0.5);
        assert_eq!(s("steps(3, jump-both)", 0.0), 0.25);
        assert_eq!(Easing::parse("steps(1, jump-none)"), None);
        assert_eq!(Easing::parse("steps(0)"), None);
    }

    #[test]
    fn linear_with_points() {
        let e = Easing::parse("linear(0, 0.25 75%, 1)").unwrap();
        assert_eq!(
            e,
            Easing::Points(vec![(0.0, 0.0), (0.25, 0.75), (1.0, 1.0)])
        );
        assert!(close(e.eval(0.375), 0.125));
        assert!(close(e.eval(0.875), 0.625));
        // missing inputs spread evenly
        let e = Easing::parse("linear(0, 0.5, 1)").unwrap();
        assert!(close(e.eval(0.25), 0.25));
        // two inputs: a flat stretch
        let e = Easing::parse("linear(0, 0.5 25% 75%, 1)").unwrap();
        assert!(close(e.eval(0.5), 0.5));
    }

    #[test]
    fn penner_curves_are_an_extension() {
        for name in [
            "quad", "cubic", "quart", "quint", "sine", "expo", "circ", "back", "elastic", "bounce",
        ] {
            for mode in ["in", "out", "in-out"] {
                let e = Easing::parse(&format!("{name}-{mode}")).unwrap();
                assert!(close(e.eval(0.0), 0.0), "{name}-{mode} at 0");
                assert!(close(e.eval(1.0), 1.0), "{name}-{mode} at 1");
            }
        }
        let q = |m: &str, t| Easing::parse(&format!("quad-{m}")).unwrap().eval(t);
        assert!(close(q("in", 0.5), 0.25));
        assert!(close(q("out", 0.5), 0.75));
        assert!(close(q("in-out", 0.25), 0.125));
        assert!(
            Easing::parse("back-in").unwrap().eval(0.2) < 0.0,
            "backs up"
        );
        assert!(
            Easing::parse("elastic-out").unwrap().eval(0.2) > 1.0,
            "overshoots"
        );
        assert_eq!(Easing::parse("quad"), None);
        assert_eq!(Easing::parse("wobble-in"), None);
    }

    #[test]
    fn shorthand_and_longhands() {
        let t = parse_shorthand("opacity 300ms ease-out, color 1s 0.5s linear").unwrap();
        assert_eq!(
            t.property,
            [
                TransitionProperty::Named(Yarn::from_static("opacity")),
                TransitionProperty::Named(Yarn::from_static("color")),
            ]
        );
        assert_eq!(t.duration, [300.0, 1000.0]);
        assert_eq!(t.delay, [0.0, 500.0]);
        assert_eq!(t.timing, [Easing::EASE_OUT, Easing::Linear]);
        let p = t.get("color").unwrap();
        assert_eq!((p.duration, p.delay), (1000.0, 500.0));
        assert!(t.get("background-color").is_none(), "not listed");

        // any order inside an item; `all` by default
        let t = parse_shorthand("200ms quad-in-out").unwrap();
        assert_eq!(t.property, [TransitionProperty::All]);
        assert!(t.get("opacity").is_some());
        assert_eq!(
            t.get("width").unwrap().timing,
            &Easing::Penner(PennerCurve::Quad, PennerMode::InOut)
        );

        // none; invalid combinations
        assert!(parse_shorthand("none").unwrap().property.is_empty());
        assert!(parse_shorthand("opacity 1s, none").is_none());
        assert!(parse_shorthand("opacity -1s").is_none());
        assert!(parse_shorthand("opacity 1s 2s 3s").is_none());

        // the last entry naming a property wins; lists repeat cyclically
        let t = TransitionStyle {
            property: parse_property_list("opacity, color, opacity").unwrap(),
            duration: parse_time_list("1s, 2s", false).unwrap(),
            delay: parse_time_list("-100ms", true).unwrap(),
            timing: parse_easing_list("ease-in, steps(2)").unwrap(),
            allow_discrete: parse_behavior_list("allow-discrete").unwrap(),
        };
        let p = t.get("opacity").unwrap();
        assert_eq!(
            (p.duration, p.delay),
            (1000.0, -100.0),
            "index 2 -> duration[0]"
        );
        assert_eq!(p.timing, &Easing::EASE_IN);
        assert!(p.allow_discrete);
        // a zero combined duration doesn't transition
        assert!(
            parse_shorthand("opacity 0s")
                .unwrap()
                .get("opacity")
                .is_none()
        );
        assert!(!TransitionStyle::default().any());
    }
}
