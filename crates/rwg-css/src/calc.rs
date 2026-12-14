//! `calc()`, `min()`, `max()`, `clamp()` for lengths (ADR-0079).
//!
//! An expression evaluates to a *sum* of lengths in distinct units
//! (`1em + 2px` stays two terms) or a plain number. The result becomes one
//! [`LengthValue`] when it has a single term. Otherwise its units have to be
//! resolved to px - font size, root font size, viewport, container - which
//! only the cascade knows: the parser reports [`Outcome::NeedsContext`], the
//! declaration is deferred (`Setter::Pending`), and the cascade parses it
//! again inside [`with_context`] where every unit resolves.
//!
//! A percentage mixed with another unit can't be resolved before layout,
//! except in `font-size` (its percentages are of the parent's size): such a
//! declaration is dropped for now.

use std::cell::Cell;

use smallvec::SmallVec;

use crate::tokenizer::Token;
use crate::values::{CalcExpr, LengthValue, ResolveCtx, length_of, length_via_function_registry};

thread_local! {
    /// What lengths resolve against while the cascade re-parses a deferred
    /// declaration ([`with_context`]); `None` while a stylesheet is parsed.
    static CONTEXT: Cell<Option<ResolveCtx>> = const { Cell::new(None) };
    // A mixed-unit expression can consume viewport dimensions before
    // layout. Keep this flag scoped to the current deferred declaration.
    static USED_VIEWPORT: Cell<bool> = const { Cell::new(false) };
    /// Set when an expression needed [`CONTEXT`] and there was none.
    static DEFERRED: Cell<bool> = const { Cell::new(false) };
    /// The element being computed's `min()` / `max()` expressions
    /// (`LengthValue::Expr` indexes into it) - see [`begin_exprs`].
    static EXPRS: std::cell::RefCell<Vec<CalcExpr>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Start collecting an element's expressions (the cascade, per element).
pub(crate) fn begin_exprs() {
    EXPRS.with(|e| e.borrow_mut().clear());
}

/// The expressions collected since [`begin_exprs`] - the style's
/// `calc_exprs`.
pub(crate) fn take_exprs() -> Vec<CalcExpr> {
    EXPRS.with(|e| std::mem::take(&mut *e.borrow_mut()))
}

/// Run `f` with lengths resolvable against `ctx`. `ctx.percent_basis` is
/// finite only where percentages resolve at cascade time (`font-size`).
/// Returns whether any calculation resolved a viewport unit to pixels.
pub(crate) fn with_context(ctx: ResolveCtx, f: impl FnOnce()) -> bool {
    let prev = CONTEXT.with(|c| c.replace(Some(ctx)));
    let previous_use = USED_VIEWPORT.with(|c| c.replace(false));
    f();
    CONTEXT.with(|c| c.set(prev));
    USED_VIEWPORT.with(|c| c.replace(previous_use))
}

/// Did an expression parsed since the last call need the cascade's
/// context? Clears the flag.
pub(crate) fn take_deferred() -> bool {
    DEFERRED.with(|d| d.replace(false))
}

/// The math functions this module evaluates.
pub(crate) fn is_math_function(name: &str) -> bool {
    ["calc", "min", "max", "clamp"]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
}

/// The outcome of a length expression.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Outcome {
    Length(LengthValue),
    /// Several units and no context to resolve them in (yet).
    NeedsContext,
    Invalid,
}

/// Evaluate the math function call starting at `toks[pos]` (a
/// `Token::Function`) as a length. Returns the outcome and the index just
/// past its `)`. [`Outcome::NeedsContext`] also raises the deferral flag
/// ([`take_deferred`]).
pub(crate) fn length(toks: &[Token<'_>], pos: usize) -> (Outcome, usize) {
    let ctx = CONTEXT.with(Cell::get);
    let mut p = Parser {
        toks,
        pos,
        ctx: ctx.as_ref(),
        needs_context: false,
    };
    let v = p.function();
    let end = p.pos;
    let out = match v {
        Some(Val::Len(sum)) => p.finish(&sum),
        Some(Val::Expr(e)) => finish_expr(e),
        // a unitless zero is a length; any other number isn't
        Some(Val::Num(0.0)) => Outcome::Length(LengthValue::Dip(0.0)),
        _ if p.needs_context => Outcome::NeedsContext,
        _ => Outcome::Invalid,
    };
    if out == Outcome::NeedsContext {
        DEFERRED.with(|d| d.set(true));
    }
    (out, end)
}

/// Evaluate the math function call at `toks[pos]` as a `<number>` -
/// `opacity: calc(1 / 3)`, `z-index: max(1, 2)` - or, with `percent`, a
/// `<number>` or `<percentage>` (as a fraction: `calc(50% / 2)` is 0.25).
/// `None` for anything else, a length included.
pub(crate) fn number(toks: &[Token<'_>], pos: usize, percent: bool) -> Option<f32> {
    let mut p = Parser {
        toks,
        pos,
        ctx: None,
        needs_context: false,
    };
    match p.function()? {
        Val::Num(n) => Some(n),
        Val::Len(sum) if percent => match sum.as_slice() {
            [LengthValue::Percent(v)] => Some(v / 100.0),
            _ => None,
        },
        _ => None,
    }
}

/// Lengths in distinct units, each a [`LengthValue`] carrying its
/// coefficient (`Auto` never appears).
type Sum = SmallVec<[LengthValue; 3]>;

#[derive(Clone, Debug)]
enum Val {
    Num(f32),
    Len(Sum),
    /// a `min()` / `max()` over percentages mixed with px - only built with
    /// the cascade's context, every other unit already px
    Expr(CalcExpr),
}

/// An expression into the element's table, as a `LengthValue::Expr` - or a
/// plain value when it folds after all.
fn finish_expr(e: CalcExpr) -> Outcome {
    match e {
        CalcExpr::Linear { px, percent: 0.0 } => Outcome::Length(LengthValue::Dip(px)),
        CalcExpr::Linear { px, percent } => match LengthValue::calc(px, percent) {
            Some(l) => Outcome::Length(l),
            None => Outcome::Invalid,
        },
        e => EXPRS.with(|x| {
            let mut x = x.borrow_mut();
            match u16::try_from(x.len()) {
                Ok(i) => {
                    x.push(e);
                    Outcome::Length(LengthValue::Expr(i))
                }
                Err(_) => Outcome::Invalid,
            }
        }),
    }
}

fn coefficient(l: LengthValue) -> f32 {
    use LengthValue::*;
    match l {
        // never a term of a sum: `Calc` is only ever a result; a content
        // size isn't a length
        Auto | Calc { .. } | Expr(_) | MinContent | MaxContent | FitContent => 0.0,
        Dip(v) | Percent(v) | Em(v) | Rem(v) | Vw(v) | Vh(v) | Vmin(v) | Vmax(v) | Cqw(v)
        | Cqh(v) | Cqi(v) | Cqb(v) | Cqmin(v) | Cqmax(v) => v,
    }
}

/// `l`'s unit with coefficient `v`.
fn with_coefficient(l: LengthValue, v: f32) -> LengthValue {
    use LengthValue::*;
    match l {
        Auto => Auto,
        Calc { .. } | Expr(_) | MinContent | MaxContent | FitContent => l,
        Dip(_) => Dip(v),
        Percent(_) => Percent(v),
        Em(_) => Em(v),
        Rem(_) => Rem(v),
        Vw(_) => Vw(v),
        Vh(_) => Vh(v),
        Vmin(_) => Vmin(v),
        Vmax(_) => Vmax(v),
        Cqw(_) => Cqw(v),
        Cqh(_) => Cqh(v),
        Cqi(_) => Cqi(v),
        Cqb(_) => Cqb(v),
        Cqmin(_) => Cqmin(v),
        Cqmax(_) => Cqmax(v),
    }
}

fn scaled(l: LengthValue, k: f32) -> LengthValue {
    with_coefficient(l, coefficient(l) * k)
}

fn same_unit(a: &LengthValue, b: &LengthValue) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

fn has_percent(sum: &Sum) -> bool {
    sum.iter().any(|t| matches!(t, LengthValue::Percent(_)))
}

fn add_term(sum: &mut Sum, t: LengthValue) {
    match sum.iter_mut().find(|s| same_unit(s, &t)) {
        Some(s) => *s = with_coefficient(*s, coefficient(*s) + coefficient(t)),
        None => sum.push(t),
    }
}

struct Parser<'a, 'i> {
    toks: &'a [Token<'i>],
    pos: usize,
    ctx: Option<&'a ResolveCtx>,
    /// an operation failed only for want of a context
    needs_context: bool,
}

impl Parser<'_, '_> {
    fn peek(&self) -> Option<&Token<'_>> {
        self.toks.get(self.pos)
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(Token::Whitespace)) {
            self.pos += 1;
        }
    }

    /// `name(` ... `)` at `pos`: a math function.
    fn function(&mut self) -> Option<Val> {
        let Some(Token::Function(name)) = self.peek() else {
            return None;
        };
        let name = name.to_ascii_lowercase();
        if !is_math_function(&name) {
            return None;
        }
        self.pos += 1;
        let mut args: SmallVec<[Val; 3]> = SmallVec::new();
        loop {
            args.push(self.sum()?);
            self.skip_ws();
            match self.peek() {
                Some(Token::Comma) => self.pos += 1,
                Some(Token::RParen) => {
                    self.pos += 1;
                    break;
                }
                _ => return None,
            }
        }
        match (name.as_str(), args.len()) {
            ("calc", 1) => args.pop(),
            ("min" | "max", 1..) => self.choose(&args, name == "max"),
            ("clamp", 3) => {
                let lo_mid = self.choose(&args[..2], true)?;
                self.choose(&[lo_mid, args[2].clone()], false)
            }
            _ => None,
        }
    }

    /// `min()` (`!max`) / `max()` of numbers, or of lengths.
    fn choose(&mut self, args: &[Val], max: bool) -> Option<Val> {
        let pick = |a: f32, b: f32| if max { a.max(b) } else { a.min(b) };
        if args.iter().all(|a| matches!(a, Val::Num(_))) {
            let nums = args.iter().filter_map(|a| match a {
                Val::Num(n) => Some(*n),
                _ => None,
            });
            return nums.reduce(pick).map(Val::Num);
        }
        // an expression among them (a nested `min()` with a percentage):
        // the result is one too
        if args.iter().any(|a| matches!(a, Val::Expr(_))) {
            let args: Vec<CalcExpr> = args
                .iter()
                .map(|a| self.expr_of(a))
                .collect::<Option<_>>()?;
            return Some(Val::Expr(if max {
                CalcExpr::Max(args)
            } else {
                CalcExpr::Min(args)
            }));
        }
        let sums: SmallVec<[&Sum; 3]> = args
            .iter()
            .map(|a| match a {
                Val::Len(s) => Some(s),
                _ => None,
            })
            .collect::<Option<_>>()?;
        // one term each, all in one unit: compare as is
        if let Some(&f) = sums[0].first()
            && sums.iter().all(|s| s.len() == 1 && same_unit(&s[0], &f))
        {
            let v = sums.iter().map(|s| coefficient(s[0])).reduce(pick)?;
            return Some(Val::Len(smallvec::smallvec![with_coefficient(f, v)]));
        }
        // no percentage (or `font-size`, whose percentages the cascade
        // resolves): compare in px
        let percent_known = self.ctx.is_some_and(|c| c.percent_basis.is_finite());
        if percent_known || !sums.iter().any(|s| has_percent(s)) {
            let px: SmallVec<[f32; 3]> = sums
                .iter()
                .map(|s| self.resolve(s))
                .collect::<Option<_>>()?;
            let v = px.into_iter().reduce(pick)?;
            return Some(Val::Len(smallvec::smallvec![LengthValue::Dip(v)]));
        }
        // a percentage against px: only layout can compare - an expression
        // (needs the context for every other unit)
        let args: Vec<CalcExpr> = args
            .iter()
            .map(|a| self.expr_of(a))
            .collect::<Option<_>>()?;
        Some(Val::Expr(if max {
            CalcExpr::Max(args)
        } else {
            CalcExpr::Min(args)
        }))
    }

    /// A length value as an expression: `px + percent%`, every other unit
    /// resolved with the context (noting when there's none).
    fn expr_of(&mut self, v: &Val) -> Option<CalcExpr> {
        // an expression belongs to an element's style: only in the cascade
        if self.ctx.is_none() {
            self.needs_context = true;
            return None;
        }
        match v {
            Val::Num(_) => None,
            Val::Expr(e) => Some(e.clone()),
            Val::Len(sum) => {
                let percent: f32 = sum
                    .iter()
                    .filter_map(|t| match t {
                        LengthValue::Percent(p) => Some(*p),
                        _ => None,
                    })
                    .sum();
                let rest: Sum = sum
                    .iter()
                    .copied()
                    .filter(|t| !matches!(t, LengthValue::Percent(_)))
                    .collect();
                let px = match rest.as_slice() {
                    [] => 0.0,
                    [LengthValue::Dip(v)] => *v,
                    _ => self.resolve(&rest)?,
                };
                Some(CalcExpr::Linear { px, percent })
            }
        }
    }

    /// `sum` in px with the context; `None` (noting why) without one.
    fn resolve(&mut self, sum: &Sum) -> Option<f32> {
        let Some(ctx) = self.ctx else {
            self.needs_context = true;
            return None;
        };
        sum.iter()
            .map(|t| {
                if t.viewport_relative() {
                    USED_VIEWPORT.with(|flag| flag.set(true));
                }
                t.resolve(ctx)
            })
            .sum()
    }

    fn finish(&mut self, sum: &Sum) -> Outcome {
        let percent: f32 = sum
            .iter()
            .filter_map(|t| match t {
                LengthValue::Percent(p) => Some(*p),
                _ => None,
            })
            .sum();
        let has_percent = sum.iter().any(|t| matches!(t, LengthValue::Percent(_)));
        match sum.as_slice() {
            [] => return Outcome::Length(LengthValue::Dip(0.0)),
            [one] => return Outcome::Length(*one),
            _ => {}
        }
        // `font-size`: its percentages resolve in the cascade too
        if let Some(ctx) = self.ctx
            && ctx.percent_basis.is_finite()
        {
            return match self.resolve(sum) {
                Some(px) => Outcome::Length(LengthValue::Dip(px)),
                None => Outcome::Invalid,
            };
        }
        // everything but the percentage, in px - plain px need no context
        let rest: Sum = sum
            .iter()
            .copied()
            .filter(|t| !matches!(t, LengthValue::Percent(_)))
            .collect();
        let px = match rest.as_slice() {
            [] => 0.0,
            [LengthValue::Dip(v)] => *v,
            _ => match self.resolve(&rest) {
                Some(px) => px,
                None => return Outcome::NeedsContext,
            },
        };
        if !has_percent {
            return Outcome::Length(LengthValue::Dip(px));
        }
        // layout knows the basis (ADR-0079 stage 2)
        match LengthValue::calc(px, percent) {
            Some(l) => Outcome::Length(l),
            None => Outcome::Invalid,
        }
    }

    /// `product (('+' | '-') product)*` - `+` / `-` need whitespace around
    /// them (else they're part of a number), which the tokenizer settles.
    fn sum(&mut self) -> Option<Val> {
        let mut acc = self.product()?;
        loop {
            let save = self.pos;
            self.skip_ws();
            let sign = match self.peek() {
                Some(Token::Delim('+')) => 1.0,
                Some(Token::Delim('-')) => -1.0,
                _ => {
                    self.pos = save;
                    return Some(acc);
                }
            };
            self.pos += 1;
            let rhs = self.product()?;
            acc = match (acc, rhs) {
                (Val::Num(a), Val::Num(b)) => Val::Num(a + sign * b),
                (Val::Len(mut a), Val::Len(b)) => {
                    for t in b {
                        add_term(&mut a, scaled(t, sign));
                    }
                    Val::Len(a)
                }
                (a @ (Val::Expr(_) | Val::Len(_)), b @ (Val::Expr(_) | Val::Len(_))) => {
                    let a = self.expr_of(&a)?;
                    let b = self.expr_of(&b)?;
                    let b = if sign < 0.0 {
                        CalcExpr::Scale(Box::new(b), -1.0)
                    } else {
                        b
                    };
                    Val::Expr(CalcExpr::Sum(vec![a, b]))
                }
                _ => return None, // `1px + 2`
            };
        }
    }

    /// `unit (('*' | '/') unit)*` - one side of `*` and the divisor of `/`
    /// must be numbers.
    fn product(&mut self) -> Option<Val> {
        let mut acc = self.unit()?;
        loop {
            let save = self.pos;
            self.skip_ws();
            let div = match self.peek() {
                Some(Token::Delim('*')) => false,
                Some(Token::Delim('/')) => true,
                _ => {
                    self.pos = save;
                    return Some(acc);
                }
            };
            self.pos += 1;
            let rhs = self.unit()?;
            acc = match (acc, rhs, div) {
                (_, Val::Num(0.0), true) => return None,
                (Val::Num(a), Val::Num(b), false) => Val::Num(a * b),
                (Val::Num(a), Val::Num(b), true) => Val::Num(a / b),
                (Val::Len(s), Val::Num(k), false) | (Val::Num(k), Val::Len(s), false) => {
                    Val::Len(s.into_iter().map(|t| scaled(t, k)).collect())
                }
                (Val::Len(s), Val::Num(k), true) => {
                    Val::Len(s.into_iter().map(|t| scaled(t, 1.0 / k)).collect())
                }
                (Val::Expr(e), Val::Num(k), false) | (Val::Num(k), Val::Expr(e), false) => {
                    Val::Expr(CalcExpr::Scale(Box::new(e), k))
                }
                (Val::Expr(e), Val::Num(k), true) => {
                    Val::Expr(CalcExpr::Scale(Box::new(e), 1.0 / k))
                }
                _ => return None, // `1px * 2px`, `2 / 1px`
            };
        }
    }

    /// A number, percentage, dimension, `( sum )` or nested math function.
    fn unit(&mut self) -> Option<Val> {
        self.skip_ws();
        let v = match self.peek()?.clone() {
            Token::Number { value, .. } => {
                self.pos += 1;
                Val::Num(value as f32)
            }
            Token::Percentage(p) => {
                self.pos += 1;
                Val::Len(smallvec::smallvec![LengthValue::Percent(p as f32)])
            }
            Token::Dimension { value, unit } => {
                let l = length_of(value as f32, &unit)?;
                self.pos += 1;
                Val::Len(smallvec::smallvec![l])
            }
            Token::LParen => {
                self.pos += 1;
                let v = self.sum()?;
                self.skip_ws();
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return None;
                }
                self.pos += 1;
                v
            }
            Token::Function(ref f) if is_math_function(f) => self.function()?,
            // a host function (ADR-0075)
            Token::Function(_) => {
                let (l, end) = length_via_function_registry(self.toks, self.pos)?;
                self.pos = end;
                Val::Len(smallvec::smallvec![l])
            }
            _ => return None,
        };
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    fn calc(src: &str) -> Outcome {
        let toks = tokenize(src);
        let (c, end) = length(&toks, 0);
        if let Outcome::Length(_) = c {
            assert_eq!(end, toks.len(), "{src}: trailing tokens");
        }
        take_deferred();
        c
    }
    fn len(l: LengthValue) -> Outcome {
        Outcome::Length(l)
    }
    fn ctx() -> ResolveCtx {
        ResolveCtx {
            font_size: 10.0,
            root_font_size: 16.0,
            viewport_w: 1000.0,
            viewport_h: 500.0,
            percent_basis: f32::NAN,
            container_size: None,
        }
    }

    #[test]
    fn one_unit_folds_at_parse_time() {
        use LengthValue::*;
        assert_eq!(calc("calc(10px * 2)"), len(Dip(20.0)));
        assert_eq!(calc("calc(1in - 6px)"), len(Dip(90.0)));
        assert_eq!(calc("calc(100% / 4)"), len(Percent(25.0)));
        assert_eq!(calc("calc(2em * 3 - 1em)"), len(Em(5.0)));
        assert_eq!(calc("calc((1px + 2px) * (1 + 1))"), len(Dip(6.0)));
        assert_eq!(calc("calc(2 * 3px + 4px / 2)"), len(Dip(8.0)));
        assert_eq!(calc("CALC(1px + calc(2px))"), len(Dip(3.0)));
        assert_eq!(calc("max(10px, 20px)"), len(Dip(20.0)));
        assert_eq!(calc("min(3em, 2em)"), len(Em(2.0)));
        assert_eq!(calc("clamp(10px, 50px, 30px)"), len(Dip(30.0)));
        assert_eq!(calc("calc(0)"), len(Dip(0.0)));
        assert_eq!(calc("calc(1px - 1px)"), len(Dip(0.0)));
    }

    #[test]
    fn mixed_units_wait_for_the_cascade() {
        assert_eq!(calc("calc(1em + 2px)"), Outcome::NeedsContext);
        assert_eq!(calc("max(10px, 2em)"), Outcome::NeedsContext);
        assert_eq!(calc("calc(min(1vw, 4px) * 2)"), Outcome::NeedsContext);
        let toks = tokenize("calc(1em + 2px)");
        let _ = length(&toks, 0);
        assert!(take_deferred());
        assert!(!take_deferred());
    }

    #[test]
    fn with_a_context_everything_but_percent_resolves() {
        use LengthValue::*;
        with_context(ctx(), || {
            assert_eq!(calc("calc(1em + 2px)"), len(Dip(12.0)));
            assert_eq!(calc("calc(1rem - 1em + 10vw)"), len(Dip(106.0)));
            assert_eq!(calc("max(10px, 2em)"), len(Dip(20.0)));
            assert_eq!(calc("clamp(1em, 50vh, 2rem)"), len(Dip(32.0)));
            // one unit stays symbolic
            assert_eq!(calc("calc(2em)"), len(Em(2.0)));
            // the percentage is left for layout, the rest resolved
            assert_eq!(
                calc("calc(50% - 1em + 4px)"),
                len(LengthValue::calc(-6.0, 50.0).unwrap())
            );
            // a min / max of a percentage against px: an expression in the
            // element's table, its other units resolved
            begin_exprs();
            assert_eq!(calc("min(100%, 300px)"), len(LengthValue::Expr(0)));
            assert_eq!(
                calc("calc(clamp(10em, 50%, 400px) - 1em)"),
                len(LengthValue::Expr(1))
            );
            let exprs = take_exprs();
            let lin = |px, percent| CalcExpr::Linear { px, percent };
            assert_eq!(
                exprs[0],
                CalcExpr::Min(vec![lin(0.0, 100.0), lin(300.0, 0.0)])
            );
            // clamp(a, b, c) = min(max(a, b), c), then minus 1em (10px)
            let clamp = CalcExpr::Min(vec![
                CalcExpr::Max(vec![lin(100.0, 0.0), lin(0.0, 50.0)]),
                lin(400.0, 0.0),
            ]);
            assert_eq!(
                exprs[1],
                CalcExpr::Sum(vec![clamp, CalcExpr::Scale(Box::new(lin(10.0, 0.0)), -1.0)])
            );
            // (a fresh table) an expression scaled, divided, and nested in
            // another max()
            assert_eq!(
                calc("calc(min(100%, 300px) * 2)"),
                len(LengthValue::Expr(0))
            );
            assert_eq!(
                calc("calc(min(100%, 300px) / 2)"),
                len(LengthValue::Expr(1))
            );
            assert_eq!(
                calc("max(min(100%, 300px), 50px)"),
                len(LengthValue::Expr(2))
            );
            // a number among lengths, an unclosed parenthesis: invalid
            assert_eq!(calc("max(min(100%, 300px), 2)"), Outcome::Invalid);
            assert_eq!(calc("calc((min(100%, 3px) + 1px)"), Outcome::Invalid);
            let more = take_exprs();
            assert_eq!(more[0].resolve(1000.0), 600.0);
            assert_eq!(more[1].resolve(200.0), 100.0);
            assert_eq!(more[2].resolve(20.0), 50.0);
            assert_eq!(more[2].resolve(1000.0), 300.0);
            // what layout gets: against a 1000px basis, 300; against 200, 200
            assert_eq!(exprs[0].resolve(1000.0), 300.0);
            assert_eq!(exprs[0].resolve(200.0), 200.0);
            assert_eq!(exprs[1].resolve(1000.0), 390.0);
            assert_eq!(exprs[1].resolve(100.0), 90.0);
        });
        // without the cascade there's no table to put it in: deferred
        assert_eq!(calc("min(100%, 300px)"), Outcome::NeedsContext);
        // font-size: its percentages are the parent's, so it folds
        let fs = ResolveCtx {
            percent_basis: 10.0,
            ..ctx()
        };
        with_context(fs, || {
            assert_eq!(calc("max(150%, 12px)"), len(LengthValue::Dip(15.0)));
        });
        // percentage + px needs nothing from the cascade
        assert_eq!(
            calc("calc(100% - 20px)"),
            len(LengthValue::calc(-20.0, 100.0).unwrap())
        );
        // beyond what `LengthValue::Calc` holds
        assert_eq!(calc("calc(400% - 20px)"), Outcome::Invalid);
        assert_eq!(calc("calc(50% - 1em)"), Outcome::NeedsContext);
        // font-size: % of the parent's size
        let fs = ResolveCtx {
            percent_basis: 10.0,
            ..ctx()
        };
        with_context(fs, || {
            assert_eq!(calc("calc(120% + 2px)"), len(Dip(14.0)));
        });
    }

    #[test]
    fn numbers_fold_and_percentages_become_fractions() {
        let n = |src: &str, pct: bool| number(&tokenize(src), 0, pct);
        assert_eq!(n("calc(1 / 4)", false), Some(0.25));
        assert_eq!(n("max(1, 2 * 3)", false), Some(6.0));
        assert_eq!(n("clamp(0, 1.5, 1)", false), Some(1.0));
        assert_eq!(n("calc(50% / 2)", true), Some(0.25));
        assert_eq!(n("calc(50%)", false), None, "no percentages here");
        assert_eq!(n("calc(1px)", true), None, "a length isn't a number");
    }

    #[test]
    fn malformed_expressions_are_invalid() {
        for bad in [
            "calc(1px + 2)",
            "calc(1px * 2px)",
            "calc(2 / 1px)",
            "calc(1px / 0)",
            "calc(5)",
            "calc(1px 2px)",
            "calc(1px +)",
            "calc((1px)",
            "calc(1zz)",
            "calc()",
            "clamp(1px, 2px)",
            "calc(1px, 2px)",
            "min(1px, 2)",
            "calc(red)",
        ] {
            assert_eq!(calc(bad), Outcome::Invalid, "{bad}");
        }
    }
}
