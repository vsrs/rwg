//! Typed component values and the low-level value parser used by
//! [`crate::properties`].
//!
//! [`LengthValue`] keeps a length **as authored** (`px` / `%` / `em` / `rem` /
//! `vw` / `vh` / `vmin` / `vmax` / `auto`); [`LengthValue::resolve`] folds it to
//! absolute px against a [`ResolveCtx`] (font size, root font size, viewport).
//! The cascade resolves relative lengths early, so `rwg-layout` only ever sees
//! `px` / `%` / `auto`
//! (`../../docs/adrs/ADR-0004.md`
//! notes; layout crate header). [`ValueParser`] is a small cursor over a token slice - `try_length`
//! / `try_color` / `try_number` / `try_ident` - used by the shorthand and
//! longhand parsers in [`crate::properties`].

use crate::named_colors::named;
use crate::tokenizer::Token;
use rwg_value::Color;
use rwg_value::names::ident;

/// A `<length>` / `<percentage>` / `auto`, normalized to DIPs where absolute,
/// then resolved with a [`ResolveCtx`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LengthValue {
    Auto,
    /// Canonical engine unit. CSS `px` and `dip` both parse to this variant.
    Dip(f32),
    Percent(f32), // 0..=100
    Em(f32),
    Rem(f32),
    Vw(f32),
    Vh(f32),
    Vmin(f32),
    Vmax(f32),
    /// Container query length units (ADR-0054): `cqw`/`cqh`/`cqi`/`cqb`/
    /// `cqmin`/`cqmax`, resolved against the nearest ancestor with
    /// `container-type` set, not the viewport. This engine has no vertical
    /// writing mode, so `Cqi` (inline axis) and `Cqw` both resolve against
    /// the container's width, and `Cqb` (block axis) / `Cqh` both resolve
    /// against its height - kept as distinct variants for spec-fidelity and
    /// forward compatibility, not because they differ today.
    Cqw(f32),
    Cqh(f32),
    Cqi(f32),
    Cqb(f32),
    Cqmin(f32),
    Cqmax(f32),
    /// `calc()` mixing a percentage with other units (ADR-0079 stage 2):
    /// `px + percent% of the basis`. Every other unit was resolved to px by
    /// the cascade, so only layout's basis is missing. The percentage is
    /// kept in hundredths (+/-327.67%) so the enum stays 8 bytes - it sits in
    /// ~25 fields of every `ComputedStyle`. Build with [`LengthValue::calc`].
    Calc {
        px: f32,
        centipercent: i16,
    },
    /// A `min()` / `max()` / `clamp()` mixing a percentage with other units -
    /// not one `px + %` sum. The index of a [`CalcExpr`] in the owning
    /// style's `calc_exprs`; only layout resolves it (ADR-0079 stage 3).
    Expr(u16),
    /// `min-content` (ADR-0186): the narrowest the box gets without
    /// overflowing - its longest word, its widest unbreakable child.
    /// Layout measures it; along the block axis it is `auto`.
    MinContent,
    /// `max-content`: as wide as the content laid out with no wrapping.
    MaxContent,
    /// `fit-content`: `max-content`, but no wider than the space there is,
    /// nor narrower than `min-content`.
    FitContent,
}

impl LengthValue {
    /// `min-content`, `max-content` or `fit-content`: what layout measures
    /// from the content (ADR-0186).
    pub fn is_intrinsic(self) -> bool {
        matches!(
            self,
            LengthValue::MinContent | LengthValue::MaxContent | LengthValue::FitContent
        )
    }
}

/// A length expression only layout can resolve, its leaves `px + percent%`
/// (every other unit already resolved by the cascade) - what a
/// [`LengthValue::Expr`] points at.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcExpr {
    Linear { px: f32, percent: f32 },
    Sum(Vec<CalcExpr>),
    Scale(Box<CalcExpr>, f32),
    Min(Vec<CalcExpr>),
    Max(Vec<CalcExpr>),
}

impl CalcExpr {
    /// The value in px, `basis` being what 100% is.
    pub fn resolve(&self, basis: f32) -> f32 {
        match self {
            CalcExpr::Linear { px, percent } => px + percent / 100.0 * basis,
            CalcExpr::Sum(v) => v.iter().map(|e| e.resolve(basis)).sum(),
            CalcExpr::Scale(e, k) => e.resolve(basis) * k,
            CalcExpr::Min(v) => v
                .iter()
                .map(|e| e.resolve(basis))
                .fold(f32::INFINITY, f32::min),
            CalcExpr::Max(v) => v
                .iter()
                .map(|e| e.resolve(basis))
                .fold(f32::NEG_INFINITY, f32::max),
        }
    }
}

impl LengthValue {
    /// `px + percent%`, or `None` when the percentage is outside what
    /// [`LengthValue::Calc`] holds (+/-327.67%).
    pub fn calc(px: f32, percent: f32) -> Option<LengthValue> {
        let c = (percent * 100.0).round();
        (c.abs() <= i16::MAX as f32).then_some(LengthValue::Calc {
            px,
            centipercent: c as i16,
        })
    }

    /// A [`LengthValue::Calc`]'s `(px, percent)`.
    pub fn calc_parts(self) -> Option<(f32, f32)> {
        match self {
            LengthValue::Calc { px, centipercent } => Some((px, centipercent as f32 / 100.0)),
            _ => None,
        }
    }
}

/// Context for resolving relative lengths to absolute px.
#[derive(Clone, Copy, Debug)]
pub struct ResolveCtx {
    pub font_size: f32,
    pub root_font_size: f32,
    pub viewport_w: f32,
    pub viewport_h: f32,
    /// percentage basis (usually the containing block's relevant dimension)
    pub percent_basis: f32,
    /// nearest ancestor query container's (width, height) in px, as of this
    /// layout pass - `None` when there is no eligible container, in which
    /// case every `Cq*` unit computes to zero (CSS Containment section container
    /// query length units: "if no eligible container... they compute to
    /// zero" - not a fallback to viewport, unlike `vw`/`vh`).
    pub container_size: Option<(f32, f32)>,
}

impl LengthValue {
    pub(crate) fn viewport_relative(self) -> bool {
        matches!(
            self,
            Self::Vw(_) | Self::Vh(_) | Self::Vmin(_) | Self::Vmax(_)
        )
    }

    /// Resolve to px. `Auto` and percentages without a finite basis yield `None`.
    pub fn resolve(self, cx: &ResolveCtx) -> Option<f32> {
        Some(match self {
            LengthValue::Auto
            | LengthValue::MinContent
            | LengthValue::MaxContent
            | LengthValue::FitContent => return None,
            LengthValue::Dip(v) => v,
            LengthValue::Em(v) => v * cx.font_size,
            LengthValue::Rem(v) => v * cx.root_font_size,
            LengthValue::Vw(v) => v * cx.viewport_w / 100.0,
            LengthValue::Vh(v) => v * cx.viewport_h / 100.0,
            LengthValue::Vmin(v) => v * cx.viewport_w.min(cx.viewport_h) / 100.0,
            LengthValue::Vmax(v) => v * cx.viewport_w.max(cx.viewport_h) / 100.0,
            LengthValue::Cqw(v) | LengthValue::Cqi(v) => match cx.container_size {
                Some((w, _)) => v * w / 100.0,
                None => 0.0,
            },
            LengthValue::Cqh(v) | LengthValue::Cqb(v) => match cx.container_size {
                Some((_, h)) => v * h / 100.0,
                None => 0.0,
            },
            LengthValue::Cqmin(v) => match cx.container_size {
                Some((w, h)) => v * w.min(h) / 100.0,
                None => 0.0,
            },
            LengthValue::Cqmax(v) => match cx.container_size {
                Some((w, h)) => v * w.max(h) / 100.0,
                None => 0.0,
            },
            LengthValue::Percent(p) => {
                if cx.percent_basis.is_finite() {
                    p / 100.0 * cx.percent_basis
                } else {
                    return None;
                }
            }
            LengthValue::Calc { px, centipercent } => {
                if cx.percent_basis.is_finite() {
                    px + centipercent as f32 / 10_000.0 * cx.percent_basis
                } else {
                    return None;
                }
            }
            // needs the owning style's table: layout resolves it
            LengthValue::Expr(_) => return None,
        })
    }

    /// Resolve, treating `auto`/unresolved percentage as `0.0`.
    pub fn resolve_or_zero(self, cx: &ResolveCtx) -> f32 {
        self.resolve(cx).unwrap_or(0.0)
    }
}

/// Cursor over a declaration's component tokens.
pub struct ValueParser<'a, 'i> {
    toks: &'a [Token<'i>],
    pos: usize,
}

impl<'a, 'i> ValueParser<'a, 'i> {
    pub fn new(toks: &'a [Token<'i>]) -> Self {
        ValueParser { toks, pos: 0 }
    }

    pub fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(Token::Whitespace)) {
            self.pos += 1;
        }
    }

    pub fn peek(&self) -> Option<&Token<'i>> {
        self.toks.get(self.pos)
    }

    #[allow(clippy::should_implement_trait)] // deliberate cursor API, not an Iterator
    pub fn next(&mut self) -> Option<&Token<'i>> {
        let t = self.toks.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    pub fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.pos >= self.toks.len()
    }

    pub fn remaining(&self) -> &'a [Token<'i>] {
        &self.toks[self.pos..]
    }

    /// The whole token slice as a whitespace-collapsed, trimmed string, with
    /// token case preserved - handy for keyword-ish shorthands and
    /// `font-family` (whose names must keep their case).
    pub fn rest_as_string(&self) -> String {
        crate::parser::tokens_to_string(&self.toks[self.pos..])
    }

    pub fn try_ident(&mut self) -> Option<String> {
        self.skip_ws();
        match self.peek() {
            Some(Token::Ident(s)) => {
                let s = s.to_string();
                self.pos += 1;
                Some(s)
            }
            _ => None,
        }
    }

    pub fn try_keyword(&mut self, kw: &str) -> bool {
        self.skip_ws();
        if let Some(Token::Ident(s)) = self.peek()
            && s.eq_ignore_ascii_case(kw)
        {
            self.pos += 1;
            return true;
        }
        false
    }

    pub fn try_comma(&mut self) -> bool {
        self.skip_ws();
        if matches!(self.peek(), Some(Token::Comma)) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    pub fn try_number(&mut self) -> Option<f32> {
        self.skip_ws();
        match self.peek() {
            Some(Token::Number { value, .. }) => {
                let v = *value as f32;
                self.pos += 1;
                Some(v)
            }
            _ => None,
        }
    }

    /// `<number>` or `<percentage>` (percentage returned as 0..1).
    pub fn try_number_or_percent(&mut self) -> Option<f32> {
        self.skip_ws();
        match self.peek() {
            Some(Token::Number { value, .. }) => {
                let v = *value as f32;
                self.pos += 1;
                Some(v)
            }
            Some(Token::Percentage(p)) => {
                let v = *p as f32 / 100.0;
                self.pos += 1;
                Some(v)
            }
            _ => None,
        }
    }

    /// `<length>` | `<percentage>` | `auto` | `0`.
    pub fn try_length(&mut self) -> Option<LengthValue> {
        self.skip_ws();
        match self.peek()?.clone() {
            Token::Ident(s) if s.eq_ignore_ascii_case("auto") => {
                self.pos += 1;
                Some(LengthValue::Auto)
            }
            Token::Number { value: 0.0, .. } => {
                // CSS permits a unitless zero for every <length> grammar.
                self.pos += 1;
                Some(LengthValue::Dip(0.0))
            }
            Token::Percentage(p) => {
                self.pos += 1;
                Some(LengthValue::Percent(p as f32))
            }
            // `calc()` / `min()` / `max()` / `clamp()` (ADR-0079)
            Token::Function(f) if crate::calc::is_math_function(&f) => {
                match crate::calc::length(self.toks, self.pos) {
                    (crate::calc::Outcome::Length(l), end) => {
                        self.pos = end;
                        Some(l)
                    }
                    _ => None,
                }
            }
            // a host function (ADR-0075)
            Token::Function(_) => {
                let (l, end) = length_via_function_registry(self.toks, self.pos)?;
                self.pos = end;
                Some(l)
            }
            Token::Dimension { value, unit } => {
                // Resolve the unit *before* consuming the token: a `try_*`
                // method must not advance the cursor on failure, or a
                // fallback chain (try_length / try_color / try_ident, as
                // shorthand parsers use) resumes from the wrong token after
                // this one is rejected -- silently dropping whatever came
                // next. Only commit `self.pos` once we know we're returning
                // `Some`.
                let resolved = length_of(value as f32, &unit);
                if resolved.is_some() {
                    self.pos += 1;
                }
                resolved
            }
            _ => None,
        }
    }

    /// A size (ADR-0186, ADR-0217): a length, `min-content` / `max-content`
    /// / `fit-content`, or a host function returning either.
    pub fn try_size(&mut self) -> Option<LengthValue> {
        self.skip_ws();
        match self.peek()?.clone() {
            Token::Ident(s) => {
                let l = match &*s.to_ascii_lowercase() {
                    "min-content" => LengthValue::MinContent,
                    "max-content" => LengthValue::MaxContent,
                    "fit-content" => LengthValue::FitContent,
                    _ => return self.try_length(),
                };
                self.pos += 1;
                Some(l)
            }
            Token::Function(f) if !crate::calc::is_math_function(&f) => {
                let (l, end) = size_via_function_registry(self.toks, self.pos)?;
                self.pos = end;
                Some(l)
            }
            _ => self.try_length(),
        }
    }

    /// The first value of the `size` shorthand (ADR-0217): a size, and when
    /// it's a host function answering an array of two sizes, the second
    /// too - one function call giving both axes at once.
    pub fn try_size_or_pair(&mut self) -> Option<(LengthValue, Option<LengthValue>)> {
        self.skip_ws();
        if let Some(Token::Function(f)) = self.peek()
            && !crate::calc::is_math_function(f)
        {
            let (value, end) =
                host_function_value(self.toks, self.pos, crate::functions::CssExpectedType::Any)?;
            let pair = match value {
                rwg_value::Value::Array(v) if v.len() == 2 => {
                    let mut v = v.into_iter();
                    let w = size_of_value(v.next()?)?;
                    (w, Some(size_of_value(v.next()?)?))
                }
                other => (size_of_value(other)?, None),
            };
            self.pos = end;
            return Some(pair);
        }
        Some((self.try_size()?, None))
    }

    /// `<color>`: `#rgb`/`#rgba`/`#rrggbb`/`#rrggbbaa`, `rgb()/rgba()/hsl()/hsla()`
    /// and rwg's `hsv()/hsva()` extension,
    /// named, `transparent`. Returns `None` for `currentcolor` (caller resolves).
    pub fn try_color(&mut self) -> Option<Color> {
        self.skip_ws();
        match self.peek()?.clone() {
            Token::Hash { name, .. } => {
                self.pos += 1;
                parse_hex(&name)
            }
            Token::Ident(s) => {
                if s.eq_ignore_ascii_case("currentcolor") {
                    return None;
                }
                let c = named(&s)?;
                self.pos += 1;
                Some(c)
            }
            Token::Function(f) => {
                let fname = f.to_ascii_lowercase();
                if matches!(
                    fname.as_str(),
                    "rgb" | "rgba" | "hsl" | "hsla" | "hsv" | "hsva"
                ) {
                    self.pos += 1;
                    let args = self.collect_fn_args();
                    parse_color_fn(&fname, &args)
                } else {
                    self.try_color_via_function_registry()
                }
            }
            _ => None,
        }
    }

    /// Any colour function this cursor's own hand-rolled grammar doesn't
    /// recognize (`color-mix()`, ADR-0055) is delegated to
    /// `functions::CssFunctionRegistry`/`CssEvaluator` - the
    /// document-local-function extensibility of ADR-0051.
    ///
    /// The registry is the *active* one (`functions::active_registry`): the
    /// standard set while a stylesheet is parsed, a document's own (with its
    /// host-registered functions) while the cascade re-parses a declaration
    /// that `parse_declaration` deferred for calling a function the standard
    /// set doesn't know (ADR-0075). `var()` in the arguments is resolved
    /// before that re-parse (ADR-0073).
    ///
    /// A function with its own colour parser gets the arguments as written
    /// first (ADR-0138); a failure is reported to the document's
    /// diagnostics.
    fn try_color_via_function_registry(&mut self) -> Option<Color> {
        let end = matching_rparen(self.toks, self.pos)?;
        let slice = &self.toks[self.pos..=end];
        let Some(Token::Function(name)) = slice.first() else {
            return None;
        };
        let registry = crate::functions::active_registry();
        let source = crate::functions::CssColorSource::from_tokens(&slice[1..slice.len() - 1]);
        let own = registry
            .get(name)
            .and_then(|f| f.evaluate_color_source(&source));
        let result = own.unwrap_or_else(|| {
            let expr = crate::functions::parse_expr(slice)?;
            let mut evaluator = crate::functions::CssEvaluator::new(&registry);
            let context = crate::functions::CssEvalContext::default();
            match evaluator.evaluate(&expr, crate::functions::CssExpectedType::Color, &context)? {
                rwg_value::Value::Color(c) => Ok(c),
                _ => unreachable!("the evaluator checks for a colour"),
            }
        });
        match result {
            Ok(c) => {
                self.pos = end + 1;
                Some(c)
            }
            Err(e) => {
                crate::functions::report_error(name, &e);
                None
            }
        }
    }

    /// Consume tokens up to the matching `)` of a function already entered,
    /// returning them split on top-level commas / whitespace as raw numbers.
    fn collect_fn_args(&mut self) -> Vec<FnArg> {
        let mut out = Vec::new();
        let mut depth = 1;
        while let Some(t) = self.toks.get(self.pos) {
            self.pos += 1;
            match t {
                Token::LParen | Token::Function(_) => depth += 1,
                Token::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Token::Comma | Token::Whitespace => {}
                Token::Number { value, .. } => out.push(FnArg::Number(*value as f32)),
                Token::Percentage(p) => out.push(FnArg::Percent(*p as f32)),
                // a hue with its unit (`120deg`, `0.5turn`), in degrees
                Token::Dimension { value, unit, .. } => {
                    let v = *value as f32;
                    let deg = match unit.to_ascii_lowercase().as_str() {
                        "deg" => Some(v),
                        "rad" => Some(v.to_degrees()),
                        "grad" => Some(v * 0.9),
                        "turn" => Some(v * 360.0),
                        _ => None,
                    };
                    if let Some(d) = deg {
                        out.push(FnArg::Number(d));
                    }
                }
                Token::Ident(s) => out.push(FnArg::Ident(s.to_string())),
                Token::Delim('/') => out.push(FnArg::Slash),
                _ => {}
            }
        }
        out
    }
}

/// A length-valued call of a function a host registered (ADR-0075), at
/// `toks[pos]`, evaluated with the active registry: the length and the
/// index past its `)`.
pub(crate) fn length_via_function_registry(
    toks: &[Token<'_>],
    pos: usize,
) -> Option<(LengthValue, usize)> {
    let (value, next) = host_function_value(toks, pos, crate::functions::CssExpectedType::Length)?;
    Some((length_of_value(value)?, next))
}

/// A host function (ADR-0075) where a size is expected - `width`, `height`,
/// their `min-` / `max-`, `size` (ADR-0217): a length, or one of the size
/// keywords returned as a string (`"fit-content"`, `"min-content"`,
/// `"max-content"`, `"auto"`), so a function can leave the size to the
/// content.
pub(crate) fn size_via_function_registry(
    toks: &[Token<'_>],
    pos: usize,
) -> Option<(LengthValue, usize)> {
    // `Any`: a length or a keyword string, sorted out here
    let (value, next) = host_function_value(toks, pos, crate::functions::CssExpectedType::Any)?;
    Some((size_of_value(value)?, next))
}

/// A function's value as a size: a length, or a size keyword as a string.
fn size_of_value(value: rwg_value::Value) -> Option<LengthValue> {
    match &value {
        rwg_value::Value::String(s) => Some(match &*s.to_ascii_lowercase() {
            "fit-content" => LengthValue::FitContent,
            "min-content" => LengthValue::MinContent,
            "max-content" => LengthValue::MaxContent,
            "auto" => LengthValue::Auto,
            _ => return None,
        }),
        _ => length_of_value(value),
    }
}

/// Evaluate the host function call at `toks[pos]` with the active registry:
/// its value and the position after its `)`. A failure is reported; a value
/// of another type is just `None`, the caller's next try (ADR-0257).
fn host_function_value(
    toks: &[Token<'_>],
    pos: usize,
    expected: crate::functions::CssExpectedType,
) -> Option<(rwg_value::Value, usize)> {
    let end = matching_rparen(toks, pos)?;
    let slice = &toks[pos..=end];
    let registry = crate::functions::active_registry();
    let value = crate::functions::parse_expr(slice).and_then(|expr| {
        let mut evaluator = crate::functions::CssEvaluator::new(&registry);
        let context = crate::functions::CssEvalContext::default();
        evaluator.probe(&expr, expected, &context)
    });
    match value {
        Ok(value) => Some((value?, end + 1)),
        Err(e) => {
            if let Some(Token::Function(name)) = slice.first() {
                crate::functions::report_error(name, &e);
            }
            None
        }
    }
}

/// A function's value as a length: absolute units to DIP; `ex` / `ch` /
/// `fr` and anything not a length refused.
fn length_of_value(value: rwg_value::Value) -> Option<LengthValue> {
    use rwg_value::LengthUnit as U;
    let l = match value {
        rwg_value::Value::Length(length) => match length.unit {
            U::Dip => LengthValue::Dip(length.value),
            U::Percent => LengthValue::Percent(length.value),
            U::Em => LengthValue::Em(length.value),
            U::Rem => LengthValue::Rem(length.value),
            U::Vw => LengthValue::Vw(length.value),
            U::Vh => LengthValue::Vh(length.value),
            U::Vmin => LengthValue::Vmin(length.value),
            U::Vmax => LengthValue::Vmax(length.value),
            U::Cqw => LengthValue::Cqw(length.value),
            U::Cqh => LengthValue::Cqh(length.value),
            U::Cqi => LengthValue::Cqi(length.value),
            U::Cqb => LengthValue::Cqb(length.value),
            U::Cqmin => LengthValue::Cqmin(length.value),
            U::Cqmax => LengthValue::Cqmax(length.value),
            U::Pt => LengthValue::Dip(length.value * 96.0 / 72.0),
            U::Pc => LengthValue::Dip(length.value * 16.0),
            U::In => LengthValue::Dip(length.value * 96.0),
            U::Cm => LengthValue::Dip(length.value * 96.0 / 2.54),
            U::Mm => LengthValue::Dip(length.value * 96.0 / 25.4),
            U::Ex | U::Ch | U::Flex => return None,
        },
        _ => return None,
    };
    Some(l)
}

/// A `<dimension>`'s length: absolute units become DIPs, relative ones keep
/// their unit; an unknown unit (a typo like `12pzx`) is `None`, never px.
pub(crate) fn length_of(v: f32, unit: &str) -> Option<LengthValue> {
    Some(match unit.to_ascii_lowercase().as_str() {
        "px" | "dip" => LengthValue::Dip(v),
        ident::EM => LengthValue::Em(v),
        "rem" => LengthValue::Rem(v),
        "vw" => LengthValue::Vw(v),
        "vh" => LengthValue::Vh(v),
        "vmin" => LengthValue::Vmin(v),
        "vmax" => LengthValue::Vmax(v),
        "cqw" => LengthValue::Cqw(v),
        "cqh" => LengthValue::Cqh(v),
        "cqi" => LengthValue::Cqi(v),
        "cqb" => LengthValue::Cqb(v),
        "cqmin" => LengthValue::Cqmin(v),
        "cqmax" => LengthValue::Cqmax(v),
        "pt" => LengthValue::Dip(v * 96.0 / 72.0),
        "pc" => LengthValue::Dip(v * 16.0),
        "in" => LengthValue::Dip(v * 96.0),
        "cm" => LengthValue::Dip(v * 96.0 / 2.54),
        "mm" => LengthValue::Dip(v * 96.0 / 25.4),
        ident::Q => LengthValue::Dip(v * 96.0 / 101.6),
        _ => return None,
    })
}

/// Index of the `)` matching the `Token::Function` at `func_index` (which,
/// like every CSS function token, already accounts for its own opening
/// paren) - `None` if the function is never closed. Used to slice out one
/// whole function call's tokens for `functions::parse_expr` (ADR-0055),
/// mirroring `collect_fn_args`'s own balanced-paren scan without also
/// collecting `FnArg`s along the way.
fn matching_rparen(toks: &[Token], func_index: usize) -> Option<usize> {
    let mut depth = 1i32;
    for (offset, t) in toks[func_index + 1..].iter().enumerate() {
        match t {
            Token::LParen | Token::Function(_) => depth += 1,
            Token::RParen => {
                depth -= 1;
                if depth == 0 {
                    return Some(func_index + 1 + offset);
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
enum FnArg {
    Number(f32),
    Percent(f32),
    Ident(String),
    Slash,
}

/// Shared with `functions.rs`'s `color-mix()` (ADR-0055): a bare `#hex`
/// token evaluates to a colour there too, via the same hex grammar.
pub(crate) fn parse_hex(s: &str) -> Option<Color> {
    let s = s.trim();
    let hex = |b: &str| u8::from_str_radix(b, 16).ok();
    match s.len() {
        3 => {
            let r = hex(&s[0..1])?;
            let g = hex(&s[1..2])?;
            let b = hex(&s[2..3])?;
            Some(Color::rgb(r * 17, g * 17, b * 17))
        }
        4 => {
            let r = hex(&s[0..1])? * 17;
            let g = hex(&s[1..2])? * 17;
            let b = hex(&s[2..3])? * 17;
            let a = hex(&s[3..4])? * 17;
            Some(Color::rgba(r, g, b, a))
        }
        6 => Some(Color::rgb(hex(&s[0..2])?, hex(&s[2..4])?, hex(&s[4..6])?)),
        8 => Some(Color::rgba(
            hex(&s[0..2])?,
            hex(&s[2..4])?,
            hex(&s[4..6])?,
            hex(&s[6..8])?,
        )),
        _ => None,
    }
}

fn parse_color_fn(name: &str, args: &[FnArg]) -> Option<Color> {
    let nums: Vec<&FnArg> = args.iter().filter(|a| **a != FnArg::Slash).collect();
    let chan = |a: &FnArg, scale: f32| -> f32 {
        match a {
            FnArg::Number(n) => *n,
            FnArg::Percent(p) => p / 100.0 * scale,
            _ => 0.0,
        }
    };
    match name {
        "rgb" | "rgba" => {
            if nums.len() < 3 {
                return None;
            }
            let r = chan(nums[0], 255.0).round().clamp(0.0, 255.0) as u8;
            let g = chan(nums[1], 255.0).round().clamp(0.0, 255.0) as u8;
            let b = chan(nums[2], 255.0).round().clamp(0.0, 255.0) as u8;
            let a = if nums.len() >= 4 {
                match nums[3] {
                    FnArg::Number(n) => (*n * 255.0).round().clamp(0.0, 255.0) as u8,
                    FnArg::Percent(p) => (*p / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8,
                    _ => 255,
                }
            } else {
                255
            };
            Some(Color::rgba(r, g, b, a))
        }
        "hsl" | "hsla" => {
            if nums.len() < 3 {
                return None;
            }
            let h = match nums[0] {
                FnArg::Number(n) => *n,
                _ => 0.0,
            };
            let s = match nums[1] {
                FnArg::Percent(p) => p / 100.0,
                FnArg::Number(n) => *n,
                _ => 0.0,
            };
            let l = match nums[2] {
                FnArg::Percent(p) => p / 100.0,
                FnArg::Number(n) => *n,
                _ => 0.0,
            };
            let a = if nums.len() >= 4 {
                match nums[3] {
                    FnArg::Number(n) => (*n * 255.0).round().clamp(0.0, 255.0) as u8,
                    FnArg::Percent(p) => (*p / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8,
                    _ => 255,
                }
            } else {
                255
            };
            let (r, g, b) = hsl_to_rgb(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
            Some(Color::rgba(r, g, b, a))
        }
        "hsv" | "hsva" => {
            if nums.len() < 3 {
                return None;
            }
            let h = chan(nums[0], 360.0);
            let s = chan(nums[1], 1.0).clamp(0.0, 1.0);
            let v = chan(nums[2], 1.0).clamp(0.0, 1.0);
            let a = alpha(nums.get(3).copied());
            let (r, g, b) = hsv_to_rgb(h, s, v);
            Some(Color::rgba(r, g, b, a))
        }
        _ => None,
    }
}

fn alpha(arg: Option<&FnArg>) -> u8 {
    match arg {
        Some(FnArg::Number(n)) => (*n * 255.0).round().clamp(0.0, 255.0) as u8,
        Some(FnArg::Percent(p)) => (*p / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8,
        _ => 255,
    }
}

/// Shared with `functions.rs`'s registry-based `hsv()`/`hsva()` (ADR-0055) --
/// the exact same conversion the hand-rolled top-level colour parser uses.
pub(crate) fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = (h.rem_euclid(360.0)) / 60.0;
    let c = v * s;
    // X = C * (1 - |h/60 mod 2 - 1|) -- not V * (1 - |...| * S), which only
    // happens to agree with the correct value at S = 100% (C = V) and is
    // otherwise off by V*(1-S) (verified against the standard HSV->RGB
    // conversion; the previous formula's own test only ever used s: 100%,
    // which is exactly the one saturation value that can't expose it).
    let x = c * (1.0 - ((h.rem_euclid(2.0)) - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    (
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}

/// Shared with `functions.rs`'s registry-based `hsl()`/`hsla()` (ADR-0055).
pub(crate) fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let h = (h % 360.0 + 360.0) % 360.0 / 360.0;
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (
        (hue(h + 1.0 / 3.0) * 255.0).round() as u8,
        (hue(h) * 255.0).round() as u8,
        (hue(h - 1.0 / 3.0) * 255.0).round() as u8,
    )
}

#[cfg(test)]
mod tests;
