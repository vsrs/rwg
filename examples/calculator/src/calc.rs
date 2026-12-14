//! The calculator's language: expressions parsed once into a tree and
//! evaluated for a number or, with `x` in them, for every point of a plot;
//! and the names a session defines (`a = 2.5`, `f(x) = x^2 + 1`).
//!
//! Precedence, loosest first: `c ? a : b` (right to left); comparisons
//! `< <= > >= == !=` (1 or 0); `+ -`; `* /`, `%` as the remainder (before
//! an operand) and implied multiplication (`2x`, `3(x+1)`, `2pi`); unary
//! `-`; `^` (right to left: `-2^2` is -4, `2^3^2` 512); postfix `!` and
//! `%` as a hundredth (at the end or before an operator: `200*10%`,
//! `10%+1`).
//!
//! A function takes its arguments in parentheses, separated by commas
//! (`atan2(y, x)`, `max(0, sin(x))`); one with one argument also takes
//! the factor right after it (`sin x`, `sqrt 9`, `\u{221a}2`). Names are
//! read without case; letters run together split into known names, the
//! longest first (`2xpi` is `2*x*pi`). The keypad's signs read as their
//! ASCII operators: times, divide, minus, root, pi, the comparisons.

use std::cell::Cell;
use std::collections::HashMap;
use std::f64::consts::{E, PI, TAU};
use std::fmt;
use std::sync::Arc;

/// Why an expression has no value, or a definition is refused.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Empty,
    /// something that can't be here, at this char offset
    Unexpected(usize),
    /// a `(` with no `)`
    Unclosed,
    UnknownName(String),
    /// a function called with the wrong number of arguments: its name and
    /// what it takes
    Arity(String, &'static str),
    DivisionByZero,
    /// out of a function's domain (`sqrt(-1)`, `0/0`, `piecewise` with no
    /// case that holds)
    Undefined,
    /// a single `=` inside an expression
    Assign,
    /// a definition that would call itself, through others or not
    Recursive(String),
    /// a definition of a built-in name
    BuiltIn(String),
    /// a variable defined with `x` in it
    VariableOfX(String),
    /// `x` in a function that doesn't take it
    FreeX(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Empty => f.write_str("Nothing to calculate"),
            Error::Unexpected(_) => f.write_str("Check the expression"),
            Error::Unclosed => f.write_str("A bracket is open"),
            Error::UnknownName(n) => write!(f, "Unknown name \"{n}\""),
            Error::Arity(n, takes) => write!(f, "{n} takes {takes}"),
            Error::DivisionByZero => f.write_str("Can't divide by zero"),
            Error::Undefined => f.write_str("Undefined"),
            Error::Assign => f.write_str("= defines a name; compare with =="),
            Error::Recursive(n) => write!(f, "{n} would call itself"),
            Error::BuiltIn(n) => write!(f, "{n} is built in"),
            Error::VariableOfX(n) => write!(f, "{n} can't depend on x; define {n}(x)"),
            Error::FreeX(n) => write!(f, "{n} doesn't take x"),
        }
    }
}

/// The built-in functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Builtin {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
    Sinh,
    Cosh,
    Tanh,
    Asinh,
    Acosh,
    Atanh,
    Sqrt,
    Cbrt,
    Root,
    Pow,
    Exp,
    Expm1,
    Ln,
    Log10,
    Log2,
    Log,
    Log1p,
    Floor,
    Ceil,
    Round,
    Trunc,
    Abs,
    Sign,
    Min,
    Max,
    Clamp,
    Mod,
    Erf,
    Erfc,
    Gamma,
    Lgamma,
    Lerp,
    Smoothstep,
    Step,
    Fract,
    Sawtooth,
    Squarewave,
    Factorial,
    NCr,
    NPr,
    Random,
    Normal,
    Hypot,
    Piecewise,
}

/// How many arguments: exactly, one of two, or at least.
#[derive(Clone, Copy)]
enum Arity {
    Exactly(usize),
    OneOf(usize, usize),
    AtLeast(usize),
}

impl Arity {
    fn allows(self, n: usize) -> bool {
        match self {
            Arity::Exactly(k) => n == k,
            Arity::OneOf(a, b) => n == a || n == b,
            Arity::AtLeast(k) => n >= k,
        }
    }
    /// Takes one argument: callable without brackets (`sin x`).
    fn unary(self) -> bool {
        matches!(self, Arity::Exactly(1))
    }
}

/// Name, function, arity, and the arity in words for an error.
type BuiltinEntry = (&'static str, Builtin, Arity, &'static str);

const ONE: &str = "1 argument";

const BUILTINS: &[BuiltinEntry] = &[
    ("sin", Builtin::Sin, Arity::Exactly(1), ONE),
    ("cos", Builtin::Cos, Arity::Exactly(1), ONE),
    ("tan", Builtin::Tan, Arity::Exactly(1), ONE),
    ("asin", Builtin::Asin, Arity::Exactly(1), ONE),
    ("acos", Builtin::Acos, Arity::Exactly(1), ONE),
    ("atan", Builtin::Atan, Arity::Exactly(1), ONE),
    (
        "atan2",
        Builtin::Atan2,
        Arity::Exactly(2),
        "2 arguments: y, x",
    ),
    ("sinh", Builtin::Sinh, Arity::Exactly(1), ONE),
    ("cosh", Builtin::Cosh, Arity::Exactly(1), ONE),
    ("tanh", Builtin::Tanh, Arity::Exactly(1), ONE),
    ("asinh", Builtin::Asinh, Arity::Exactly(1), ONE),
    ("acosh", Builtin::Acosh, Arity::Exactly(1), ONE),
    ("atanh", Builtin::Atanh, Arity::Exactly(1), ONE),
    ("sqrt", Builtin::Sqrt, Arity::Exactly(1), ONE),
    ("cbrt", Builtin::Cbrt, Arity::Exactly(1), ONE),
    (
        "root",
        Builtin::Root,
        Arity::Exactly(2),
        "2 arguments: x, degree",
    ),
    (
        "pow",
        Builtin::Pow,
        Arity::Exactly(2),
        "2 arguments: base, power",
    ),
    ("exp", Builtin::Exp, Arity::Exactly(1), ONE),
    ("expm1", Builtin::Expm1, Arity::Exactly(1), ONE),
    ("ln", Builtin::Ln, Arity::Exactly(1), ONE),
    ("log10", Builtin::Log10, Arity::Exactly(1), ONE),
    ("log2", Builtin::Log2, Arity::Exactly(1), ONE),
    (
        "log",
        Builtin::Log,
        Arity::OneOf(1, 2),
        "1 or 2 arguments: x, base",
    ),
    ("log1p", Builtin::Log1p, Arity::Exactly(1), ONE),
    ("floor", Builtin::Floor, Arity::Exactly(1), ONE),
    ("ceil", Builtin::Ceil, Arity::Exactly(1), ONE),
    ("round", Builtin::Round, Arity::Exactly(1), ONE),
    ("trunc", Builtin::Trunc, Arity::Exactly(1), ONE),
    ("abs", Builtin::Abs, Arity::Exactly(1), ONE),
    ("sign", Builtin::Sign, Arity::Exactly(1), ONE),
    (
        "min",
        Builtin::Min,
        Arity::AtLeast(1),
        "1 or more arguments",
    ),
    (
        "max",
        Builtin::Max,
        Arity::AtLeast(1),
        "1 or more arguments",
    ),
    (
        "clamp",
        Builtin::Clamp,
        Arity::Exactly(3),
        "3 arguments: x, low, high",
    ),
    ("mod", Builtin::Mod, Arity::Exactly(2), "2 arguments"),
    ("erf", Builtin::Erf, Arity::Exactly(1), ONE),
    ("erfc", Builtin::Erfc, Arity::Exactly(1), ONE),
    ("gamma", Builtin::Gamma, Arity::Exactly(1), ONE),
    ("lgamma", Builtin::Lgamma, Arity::Exactly(1), ONE),
    (
        "lerp",
        Builtin::Lerp,
        Arity::Exactly(3),
        "3 arguments: a, b, t",
    ),
    (
        "smoothstep",
        Builtin::Smoothstep,
        Arity::Exactly(3),
        "3 arguments: edge0, edge1, x",
    ),
    (
        "step",
        Builtin::Step,
        Arity::Exactly(2),
        "2 arguments: edge, x",
    ),
    ("fract", Builtin::Fract, Arity::Exactly(1), ONE),
    ("sawtooth", Builtin::Sawtooth, Arity::Exactly(1), ONE),
    ("squarewave", Builtin::Squarewave, Arity::Exactly(1), ONE),
    ("factorial", Builtin::Factorial, Arity::Exactly(1), ONE),
    ("ncr", Builtin::NCr, Arity::Exactly(2), "2 arguments: n, r"),
    ("npr", Builtin::NPr, Arity::Exactly(2), "2 arguments: n, r"),
    (
        "random",
        Builtin::Random,
        Arity::OneOf(0, 2),
        "no arguments, or 2: low, high",
    ),
    (
        "normal",
        Builtin::Normal,
        Arity::OneOf(0, 2),
        "no arguments, or 2: mean, deviation",
    ),
    ("hypot", Builtin::Hypot, Arity::Exactly(2), "2 arguments"),
    (
        "piecewise",
        Builtin::Piecewise,
        Arity::AtLeast(2),
        "pairs of condition, value",
    ),
];

const CONSTANTS: &[(&str, f64)] = &[("pi", PI), ("e", E), ("tau", TAU), ("inf", f64::INFINITY)];

fn builtin(name: &str) -> Option<&'static BuiltinEntry> {
    BUILTINS.iter().find(|b| b.0 == name)
}

fn constant(name: &str) -> Option<f64> {
    CONSTANTS.iter().find(|c| c.0 == name).map(|c| c.1)
}

/// The names of the built-in functions, for the page's list.
pub fn builtin_names() -> impl Iterator<Item = &'static str> {
    BUILTINS.iter().map(|b| b.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Num(f64),
    X,
    /// a user function's parameter, by position
    Param(usize),
    /// a user variable, looked up when evaluated
    Var(Arc<str>),
    Neg(Box<Node>),
    Bin(Bin, Box<Node>, Box<Node>),
    Cond(Box<Node>, Box<Node>, Box<Node>),
    Percent(Box<Node>),
    Factorial(Box<Node>),
    Call(Builtin, Vec<Node>),
    /// a user function, looked up when evaluated
    User(Arc<str>, Vec<Node>),
}

/// A user function: its parameters and body.
#[derive(Clone, Debug)]
struct UserFn {
    params: Vec<String>,
    body: Node,
    /// the user names its body calls or reads, for refusing a cycle
    uses: Vec<String>,
}

/// The names a session defined, as of one moment: an expression holds the
/// one it was parsed against, so a plot's worker reads it unshared.
#[derive(Clone, Debug, Default)]
pub struct Env {
    vars: HashMap<String, f64>,
    funcs: HashMap<String, UserFn>,
}

/// What a line of input was.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// a value: `2+2`
    Value(f64),
    /// a function of `x` to plot: `sin(x)`
    Plot,
    /// `a = 2.5`: the name and its value
    Variable(String, f64),
    /// `f(x) = x^2`: the name and its parameters
    Function(String, Vec<String>),
}

/// The calculator's session: the names defined so far.
#[derive(Default)]
pub struct Session {
    env: Arc<Env>,
}

impl Session {
    /// Parse `text` against the names defined now.
    pub fn parse(&self, text: &str) -> Result<Expr, Error> {
        let mut p = Parser::new(text, &self.env, &[], None)?;
        let root = p.top()?;
        Ok(Expr {
            root,
            uses_x: p.uses_x,
            env: self.env.clone(),
        })
    }

    /// Run a line: a definition is kept (and replaces an earlier one of
    /// the name); an expression is evaluated, unless it's a function of
    /// `x`.
    pub fn run(&mut self, text: &str) -> Result<Outcome, Error> {
        if let Some((name, params, body)) = definition(text)? {
            return self.define(&name, params, body);
        }
        let e = self.parse(text)?;
        if e.uses_x() {
            return Ok(Outcome::Plot);
        }
        e.value().map(Outcome::Value)
    }

    /// What `text` is, without keeping a definition: for a preview.
    pub fn check(&self, text: &str) -> Result<Outcome, Error> {
        let mut scratch = Session {
            env: self.env.clone(),
        };
        scratch.run(text)
    }

    fn define(
        &mut self,
        name: &str,
        params: Option<Vec<String>>,
        body: &str,
    ) -> Result<Outcome, Error> {
        if builtin(name).is_some() || constant(name).is_some() || name == "x" {
            return Err(Error::BuiltIn(name.to_owned()));
        }
        let mut env = (*self.env).clone();
        let outcome = match params {
            None => {
                // `a = a + 1` reads the value `a` has now
                let mut p = Parser::new(body, &self.env, &[], None)?;
                let root = p.top()?;
                if p.uses_x {
                    return Err(Error::VariableOfX(name.to_owned()));
                }
                let v = Expr {
                    root,
                    uses_x: false,
                    env: self.env.clone(),
                }
                .value()?;
                env.funcs.remove(name);
                env.vars.insert(name.to_owned(), v);
                Outcome::Variable(name.to_owned(), v)
            }
            Some(params) => {
                let mut p = Parser::new(body, &self.env, &params, Some(name))?;
                let root = p.top()?;
                if p.uses_x {
                    return Err(Error::FreeX(name.to_owned()));
                }
                // calls of others that call it back
                if self.reaches(&p.uses, name) {
                    return Err(Error::Recursive(name.to_owned()));
                }
                env.vars.remove(name);
                env.funcs.insert(
                    name.to_owned(),
                    UserFn {
                        params: params.clone(),
                        body: root,
                        uses: p.uses,
                    },
                );
                Outcome::Function(name.to_owned(), params)
            }
        };
        self.env = Arc::new(env);
        Ok(outcome)
    }

    /// Whether following the user names in `uses` comes back to `name`.
    fn reaches(&self, uses: &[String], name: &str) -> bool {
        let mut seen: Vec<&str> = Vec::new();
        let mut stack: Vec<&str> = uses.iter().map(String::as_str).collect();
        while let Some(n) = stack.pop() {
            if n == name {
                return true;
            }
            if seen.contains(&n) {
                continue;
            }
            seen.push(n);
            if let Some(f) = self.env.funcs.get(n) {
                stack.extend(f.uses.iter().map(String::as_str));
            }
        }
        false
    }
}

/// A definition's parts: the name, the parameters if it's a function, the
/// body's text.
type Definition<'a> = (String, Option<Vec<String>>, &'a str);

/// `name = body` or `name(p, q) = body`; `None` for an expression.
fn definition(text: &str) -> Result<Option<Definition<'_>>, Error> {
    // a single `=`, not part of `==`, `<=`, `>=`, `!=`
    let bytes = text.as_bytes();
    let at = (0..bytes.len()).find(|&i| {
        bytes[i] == b'='
            && bytes.get(i + 1) != Some(&b'=')
            && (i == 0 || !matches!(bytes[i - 1], b'=' | b'<' | b'>' | b'!'))
    });
    let Some(at) = at else {
        return Ok(None);
    };
    let (head, body) = (text[..at].trim(), &text[at + 1..]);
    let name_end = head
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(head.len());
    let name = head[..name_end].to_lowercase();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(Error::Assign);
    }
    let rest = head[name_end..].trim();
    if rest.is_empty() {
        return Ok(Some((name, None, body)));
    }
    let inner = rest
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .ok_or(Error::Assign)?;
    let params: Vec<String> = inner.split(',').map(|p| p.trim().to_lowercase()).collect();
    let ok = |p: &String| {
        p.starts_with(|c: char| c.is_ascii_alphabetic())
            && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    if params.iter().all(ok) {
        Ok(Some((name, Some(params), body)))
    } else {
        Err(Error::Assign)
    }
}

/// A parsed expression; `Send`, so a plot's worker evaluates it.
#[derive(Clone, Debug)]
pub struct Expr {
    root: Node,
    uses_x: bool,
    env: Arc<Env>,
}

impl Expr {
    /// Parse `text` with no names defined.
    pub fn parse(text: &str) -> Result<Expr, Error> {
        Session::default().parse(text)
    }

    /// It has `x` in it: a function to plot, not a number.
    pub fn uses_x(&self) -> bool {
        self.uses_x
    }

    /// Its value at `x`, NaN where it has none: for a plot.
    pub fn at(&self, x: f64) -> f64 {
        let mut e = Eval {
            env: &self.env,
            x,
            check: false,
            depth: 0,
        };
        e.node(&self.root, &[]).unwrap_or(f64::NAN)
    }

    /// Its value, or why it has none. An infinite one is a value (`inf`,
    /// `ln(0)`); a zero divisor isn't.
    pub fn value(&self) -> Result<f64, Error> {
        let mut e = Eval {
            env: &self.env,
            x: f64::NAN,
            check: true,
            depth: 0,
        };
        let v = e.node(&self.root, &[])?;
        if v.is_nan() {
            Err(Error::Undefined)
        } else {
            Ok(v)
        }
    }
}

/// How deep user functions may call each other: a cycle is refused when
/// it's defined, but a long chain shouldn't take the stack.
const MAX_DEPTH: u32 = 256;

struct Eval<'a> {
    env: &'a Env,
    x: f64,
    /// a value for the display: a zero divisor is an error, not inf
    check: bool,
    depth: u32,
}

impl Eval<'_> {
    fn node(&mut self, n: &Node, params: &[f64]) -> Result<f64, Error> {
        Ok(match n {
            Node::Num(v) => *v,
            Node::X => self.x,
            Node::Param(i) => params.get(*i).copied().unwrap_or(f64::NAN),
            Node::Var(name) => self.env.vars.get(&**name).copied().unwrap_or(f64::NAN),
            Node::Neg(a) => -self.node(a, params)?,
            Node::Bin(op, a, b) => {
                let (a, b) = (self.node(a, params)?, self.node(b, params)?);
                if self.check && matches!(op, Bin::Div | Bin::Mod) && b == 0.0 {
                    return Err(Error::DivisionByZero);
                }
                bin(*op, a, b)
            }
            Node::Cond(c, a, b) => {
                if truthy(self.node(c, params)?) {
                    self.node(a, params)?
                } else {
                    self.node(b, params)?
                }
            }
            Node::Percent(a) => self.node(a, params)? / 100.0,
            Node::Factorial(a) => factorial(self.node(a, params)?),
            // its cases only as far as one holds
            Node::Call(Builtin::Piecewise, args) => {
                let mut cases = args.chunks(2);
                loop {
                    match cases.next() {
                        Some([c, v]) => {
                            if truthy(self.node(c, params)?) {
                                break self.node(v, params)?;
                            }
                        }
                        Some([otherwise]) => break self.node(otherwise, params)?,
                        _ => break f64::NAN,
                    }
                }
            }
            Node::Call(f, args) => {
                let mut vals = [0.0; 3];
                if args.len() <= vals.len() {
                    for (slot, a) in vals.iter_mut().zip(args) {
                        *slot = self.node(a, params)?;
                    }
                    call(*f, &vals[..args.len()])
                } else {
                    let mut many = Vec::with_capacity(args.len());
                    for a in args {
                        many.push(self.node(a, params)?);
                    }
                    call(*f, &many)
                }
            }
            Node::User(name, args) => {
                let Some(f) = self.env.funcs.get(&**name) else {
                    return Ok(f64::NAN);
                };
                if self.depth >= MAX_DEPTH {
                    return Ok(f64::NAN);
                }
                let mut vals = Vec::with_capacity(args.len());
                for a in args {
                    vals.push(self.node(a, params)?);
                }
                self.depth += 1;
                let v = self.node(&f.body, &vals);
                self.depth -= 1;
                v?
            }
        })
    }
}

fn truthy(v: f64) -> bool {
    v != 0.0 && !v.is_nan()
}

fn bin(op: Bin, a: f64, b: f64) -> f64 {
    let flag = |c: bool| if c { 1.0 } else { 0.0 };
    match op {
        Bin::Add => a + b,
        Bin::Sub => a - b,
        Bin::Mul => a * b,
        Bin::Div => a / b,
        // the divisor's sign, as in mathematics: -7 % 3 is 2
        Bin::Mod => a - b * (a / b).floor(),
        Bin::Pow => a.powf(b),
        Bin::Lt => flag(a < b),
        Bin::Le => flag(a <= b),
        Bin::Gt => flag(a > b),
        Bin::Ge => flag(a >= b),
        Bin::Eq => flag(a == b),
        Bin::Ne => flag(a != b),
    }
}

fn call(f: Builtin, v: &[f64]) -> f64 {
    let arg = |i: usize| v.get(i).copied().unwrap_or(f64::NAN);
    let (a, b, c) = (arg(0), arg(1), arg(2));
    match f {
        Builtin::Sin => a.sin(),
        Builtin::Cos => a.cos(),
        Builtin::Tan => a.tan(),
        Builtin::Asin => a.asin(),
        Builtin::Acos => a.acos(),
        Builtin::Atan => a.atan(),
        Builtin::Atan2 => a.atan2(b),
        Builtin::Sinh => a.sinh(),
        Builtin::Cosh => a.cosh(),
        Builtin::Tanh => a.tanh(),
        Builtin::Asinh => a.asinh(),
        Builtin::Acosh => a.acosh(),
        Builtin::Atanh => a.atanh(),
        Builtin::Sqrt => a.sqrt(),
        Builtin::Cbrt => a.cbrt(),
        Builtin::Root if b == 0.0 || !b.is_finite() => f64::NAN,
        Builtin::Root if b == 3.0 => a.cbrt(),
        Builtin::Root if a < 0.0 && b.abs() % 2.0 == 1.0 => -(-a).powf(1.0 / b),
        Builtin::Root if a < 0.0 => f64::NAN,
        Builtin::Root => a.powf(1.0 / b),
        Builtin::Pow => a.powf(b),
        Builtin::Exp => a.exp(),
        Builtin::Expm1 => a.exp_m1(),
        Builtin::Ln => a.ln(),
        Builtin::Log10 => a.log10(),
        Builtin::Log2 => a.log2(),
        Builtin::Log if v.len() == 2 && (b <= 0.0 || b == 1.0) => f64::NAN,
        Builtin::Log if v.len() == 2 => a.ln() / b.ln(),
        Builtin::Log => a.log10(),
        Builtin::Log1p => a.ln_1p(),
        Builtin::Floor => a.floor(),
        Builtin::Ceil => a.ceil(),
        Builtin::Round => a.round(),
        Builtin::Trunc => a.trunc(),
        Builtin::Abs => a.abs(),
        Builtin::Sign => {
            if a == 0.0 || a.is_nan() {
                a
            } else {
                a.signum()
            }
        }
        Builtin::Min => v.iter().copied().fold(f64::INFINITY, f64::min),
        Builtin::Max => v.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        Builtin::Clamp => a.max(b).min(c),
        Builtin::Mod => bin(Bin::Mod, a, b),
        Builtin::Erf => libm::erf(a),
        Builtin::Erfc => libm::erfc(a),
        Builtin::Gamma => libm::tgamma(a),
        Builtin::Lgamma => libm::lgamma(a),
        Builtin::Lerp => a + (b - a) * c,
        Builtin::Smoothstep => {
            let t = ((c - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
        Builtin::Step => {
            if b < a {
                0.0
            } else {
                1.0
            }
        }
        Builtin::Fract => a - a.floor(),
        // period 2 pi, from -1 to 1, rising through 0 at 0, as sin
        Builtin::Sawtooth => {
            let t = a / TAU + 0.5;
            2.0 * (t - t.floor()) - 1.0
        }
        Builtin::Squarewave => call(Builtin::Sign, &[a.sin()]),
        Builtin::Factorial => factorial(a),
        Builtin::NCr => choose(a, b, true),
        Builtin::NPr => choose(a, b, false),
        Builtin::Random if v.len() == 2 => a + (b - a) * random(),
        Builtin::Random => random(),
        Builtin::Normal => {
            // Box-Muller
            let (u, w) = (1.0 - random(), random());
            let z = (-2.0 * u.ln()).sqrt() * (TAU * w).cos();
            if v.len() == 2 { a + b * z } else { z }
        }
        Builtin::Hypot => a.hypot(b),
        // evaluated case by case, in `Eval::node`
        Builtin::Piecewise => f64::NAN,
    }
}

/// `n!`: exact for whole numbers up to 170, `gamma(n + 1)` between them.
fn factorial(n: f64) -> f64 {
    if n.fract() != 0.0 {
        return libm::tgamma(n + 1.0);
    }
    if n < 0.0 {
        return f64::NAN;
    }
    if n > 170.0 {
        return f64::INFINITY;
    }
    (1..=n as u32).map(f64::from).product()
}

/// `nCr` (`combinations`) or `nPr`, for whole `0 <= r <= n`.
fn choose(n: f64, r: f64, combinations: bool) -> f64 {
    if n.fract() != 0.0 || r.fract() != 0.0 || r < 0.0 || r > n {
        return f64::NAN;
    }
    let r = if combinations { r.min(n - r) } else { r };
    let mut v = 1.0;
    for i in 0..r as u64 {
        v *= n - i as f64;
        if combinations {
            v /= i as f64 + 1.0;
        }
    }
    if combinations { v.round() } else { v }
}

thread_local! {
    static RNG: Cell<u64> = Cell::new(seed());
}

fn seed() -> u64 {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    // a thread of its own, a stream of its own
    let here = &t as *const u64 as u64;
    (t ^ here.rotate_left(32)) | 1
}

/// Uniform in [0, 1): xorshift64*, one stream per thread.
fn random() -> f64 {
    RNG.with(|s| {
        let mut x = s.get();
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        s.set(x);
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    })
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Word(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    Bang,
    Root,
    Open,
    Close,
    Comma,
    Question,
    Colon,
    Cmp(Bin),
    Assign,
}

#[derive(Clone, Debug)]
struct Token {
    tok: Tok,
    /// char offset in the text
    pos: usize,
}

/// The minus sign the display shows (U+2212).
const MINUS: char = '\u{2212}';

fn lex(text: &str) -> Result<Vec<Token>, Error> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (c, next) = (chars[i], chars.get(i + 1).copied());
        let pos = i;
        let simple = match (c, next) {
            ('<', Some('=')) => Some((Tok::Cmp(Bin::Le), 2)),
            ('>', Some('=')) => Some((Tok::Cmp(Bin::Ge), 2)),
            ('=', Some('=')) => Some((Tok::Cmp(Bin::Eq), 2)),
            ('!', Some('=')) => Some((Tok::Cmp(Bin::Ne), 2)),
            ('<', _) => Some((Tok::Cmp(Bin::Lt), 1)),
            ('>', _) => Some((Tok::Cmp(Bin::Gt), 1)),
            ('\u{2264}', _) => Some((Tok::Cmp(Bin::Le), 1)),
            ('\u{2265}', _) => Some((Tok::Cmp(Bin::Ge), 1)),
            ('\u{2260}', _) => Some((Tok::Cmp(Bin::Ne), 1)),
            ('=', _) => Some((Tok::Assign, 1)),
            ('+', _) => Some((Tok::Plus, 1)),
            ('-' | '\u{2212}', _) => Some((Tok::Minus, 1)),
            ('*' | '\u{d7}' | '\u{22c5}', _) => Some((Tok::Star, 1)),
            ('/' | '\u{f7}', _) => Some((Tok::Slash, 1)),
            ('^', _) => Some((Tok::Caret, 1)),
            ('%', _) => Some((Tok::Percent, 1)),
            ('!', _) => Some((Tok::Bang, 1)),
            ('\u{221a}', _) => Some((Tok::Root, 1)),
            ('(', _) => Some((Tok::Open, 1)),
            (')', _) => Some((Tok::Close, 1)),
            (',', _) => Some((Tok::Comma, 1)),
            ('?', _) => Some((Tok::Question, 1)),
            (':', _) => Some((Tok::Colon, 1)),
            ('\u{3c0}', _) => Some((Tok::Word("pi".into()), 1)),
            ('\u{3c4}', _) => Some((Tok::Word("tau".into()), 1)),
            ('\u{221e}', _) => Some((Tok::Word("inf".into()), 1)),
            _ => None,
        };
        if let Some((tok, len)) = simple {
            out.push(Token { tok, pos });
            i += len;
        } else if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // an exponent: `1e3`, `2.5e-4` - not `2e` (2 times e)
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && matches!(chars[j], '+' | '-' | MINUS) {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            // the display's minus sign, as Rust reads one
            let s: String = chars[start..i]
                .iter()
                .map(|&c| if c == MINUS { '-' } else { c })
                .collect();
            let v = s.parse::<f64>().map_err(|_| Error::Unexpected(start))?;
            out.push(Token {
                tok: Tok::Num(v),
                pos,
            });
        } else if c.is_ascii_alphabetic() || c == '_' {
            // letters, then digits and underscores (`log10`, `a_1`)
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphabetic() || chars[i] == '_') {
                i += 1;
            }
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
            out.push(Token {
                tok: Tok::Word(word),
                pos,
            });
        } else {
            return Err(Error::Unexpected(pos));
        }
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    at: usize,
    env: &'a Env,
    /// the parameters of the function being defined
    params: &'a [String],
    /// the name being defined: its body can't call it
    defining: Option<&'a str>,
    uses_x: bool,
    /// the user names read, for refusing a cycle
    uses: Vec<String>,
    /// the text's length, where an error at the end points
    end: usize,
}

impl<'a> Parser<'a> {
    fn new(
        text: &str,
        env: &'a Env,
        params: &'a [String],
        defining: Option<&'a str>,
    ) -> Result<Parser<'a>, Error> {
        let tokens = lex(text)?;
        if tokens.is_empty() {
            return Err(Error::Empty);
        }
        let mut p = Parser {
            tokens: Vec::new(),
            at: 0,
            env,
            params,
            defining,
            uses_x: false,
            uses: Vec::new(),
            end: text.chars().count(),
        };
        p.tokens = p.split_words(tokens)?;
        Ok(p)
    }

    /// Whether `name` means something here (the name being defined does,
    /// so that its body calling it says so).
    fn known(&self, name: &str) -> bool {
        name == "x"
            || self.params.iter().any(|p| p == name)
            || builtin(name).is_some()
            || constant(name).is_some()
            || self.defining == Some(name)
            || self.env.vars.contains_key(name)
            || self.env.funcs.contains_key(name)
    }

    /// Words run together split into known names, the longest first; a
    /// word known whole stays whole.
    fn split_words(&self, tokens: Vec<Token>) -> Result<Vec<Token>, Error> {
        let mut out = Vec::with_capacity(tokens.len());
        for t in tokens {
            let Tok::Word(word) = &t.tok else {
                out.push(t);
                continue;
            };
            if self.known(word) {
                out.push(t);
                continue;
            }
            let mut rest = word.as_str();
            let mut pos = t.pos;
            while !rest.is_empty() {
                let len = (1..=rest.len())
                    .rev()
                    .find(|&n| rest.is_char_boundary(n) && self.known(&rest[..n]));
                let Some(len) = len else {
                    return Err(Error::UnknownName(rest.to_owned()));
                };
                out.push(Token {
                    tok: Tok::Word(rest[..len].to_owned()),
                    pos,
                });
                rest = &rest[len..];
                pos += len;
            }
        }
        Ok(out)
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at).map(|t| &t.tok)
    }

    fn peek2(&self) -> Option<&Tok> {
        self.tokens.get(self.at + 1).map(|t| &t.tok)
    }

    fn here(&self) -> usize {
        self.tokens.get(self.at).map_or(self.end, |t| t.pos)
    }

    fn eat(&mut self, tok: &Tok) -> bool {
        if self.peek() == Some(tok) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    /// The whole text as one expression.
    fn top(&mut self) -> Result<Node, Error> {
        let n = self.ternary()?;
        match self.peek() {
            None => Ok(n),
            Some(Tok::Assign) => Err(Error::Assign),
            Some(_) => Err(Error::Unexpected(self.here())),
        }
    }

    fn ternary(&mut self) -> Result<Node, Error> {
        let c = self.comparison()?;
        if !self.eat(&Tok::Question) {
            return Ok(c);
        }
        let a = self.ternary()?;
        if !self.eat(&Tok::Colon) {
            return Err(Error::Unexpected(self.here()));
        }
        let b = self.ternary()?;
        Ok(Node::Cond(c.into(), a.into(), b.into()))
    }

    fn comparison(&mut self) -> Result<Node, Error> {
        let mut left = self.sum()?;
        while let Some(&Tok::Cmp(op)) = self.peek() {
            self.at += 1;
            left = Node::Bin(op, left.into(), self.sum()?.into());
        }
        Ok(left)
    }

    fn sum(&mut self) -> Result<Node, Error> {
        let mut left = self.product()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Plus) => Bin::Add,
                Some(Tok::Minus) => Bin::Sub,
                _ => return Ok(left),
            };
            self.at += 1;
            left = Node::Bin(op, left.into(), self.product()?.into());
        }
    }

    /// Whether `t` starts an operand: after a `%`, that's the remainder. A
    /// sign isn't one: `10%+1` adds to a hundredth (`mod(7, -3)` takes a
    /// negative divisor).
    fn starts_operand(t: Option<&Tok>) -> bool {
        matches!(t, Some(Tok::Num(_) | Tok::Word(_) | Tok::Open | Tok::Root))
    }

    fn product(&mut self) -> Result<Node, Error> {
        let mut left = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Star) => Bin::Mul,
                Some(Tok::Slash) => Bin::Div,
                Some(Tok::Percent) => Bin::Mod,
                // implied: the next factor follows straight on
                Some(Tok::Num(_) | Tok::Word(_) | Tok::Open | Tok::Root) => {
                    left = Node::Bin(Bin::Mul, left.into(), self.power()?.into());
                    continue;
                }
                _ => return Ok(left),
            };
            self.at += 1;
            left = Node::Bin(op, left.into(), self.unary()?.into());
        }
    }

    fn unary(&mut self) -> Result<Node, Error> {
        if self.eat(&Tok::Minus) {
            return Ok(Node::Neg(self.unary()?.into()));
        }
        if self.eat(&Tok::Plus) {
            return self.unary();
        }
        self.power()
    }

    fn power(&mut self) -> Result<Node, Error> {
        let base = self.postfix()?;
        if self.eat(&Tok::Caret) {
            return Ok(Node::Bin(Bin::Pow, base.into(), self.unary()?.into()));
        }
        Ok(base)
    }

    fn postfix(&mut self) -> Result<Node, Error> {
        let mut n = self.atom()?;
        loop {
            match self.peek() {
                Some(Tok::Bang) => n = Node::Factorial(n.into()),
                // a hundredth unless an operand follows: then it's the
                // remainder, in `product`
                Some(Tok::Percent) if !Self::starts_operand(self.peek2()) => {
                    n = Node::Percent(n.into())
                }
                _ => return Ok(n),
            }
            self.at += 1;
        }
    }

    fn atom(&mut self) -> Result<Node, Error> {
        let pos = self.here();
        let Some(tok) = self.tokens.get(self.at).map(|t| t.tok.clone()) else {
            return Err(Error::Unexpected(pos));
        };
        self.at += 1;
        match tok {
            Tok::Num(v) => Ok(Node::Num(v)),
            Tok::Open => self.closed(),
            Tok::Root => Ok(Node::Call(Builtin::Sqrt, vec![self.power()?])),
            Tok::Word(name) => self.name(name),
            _ => Err(Error::Unexpected(pos)),
        }
    }

    fn name(&mut self, name: String) -> Result<Node, Error> {
        if let Some(i) = self.params.iter().position(|p| *p == name) {
            return Ok(Node::Param(i));
        }
        if name == "x" {
            self.uses_x = true;
            return Ok(Node::X);
        }
        if let Some(v) = constant(&name) {
            return Ok(Node::Num(v));
        }
        if self.defining == Some(name.as_str()) {
            return Err(Error::Recursive(name));
        }
        if self.env.vars.contains_key(&name) {
            self.uses.push(name.clone());
            return Ok(Node::Var(name.into()));
        }
        if let Some(&(_, f, arity, takes)) = builtin(&name) {
            let args = self.args(arity.unary())?;
            if !arity.allows(args.len()) {
                return Err(Error::Arity(name, takes));
            }
            return Ok(Node::Call(f, args));
        }
        if let Some(f) = self.env.funcs.get(&name) {
            let n = f.params.len();
            let args = self.args(n == 1)?;
            if args.len() != n {
                let takes = if n == 1 { ONE } else { "its arguments" };
                return Err(Error::Arity(name, takes));
            }
            self.uses.push(name.clone());
            return Ok(Node::User(name.into(), args));
        }
        Err(Error::UnknownName(name))
    }

    /// A call's arguments: in brackets, or the factor after it when it
    /// takes one (`sin x`).
    fn args(&mut self, bare: bool) -> Result<Vec<Node>, Error> {
        if !self.eat(&Tok::Open) {
            if bare {
                return Ok(vec![self.power()?]);
            }
            return Err(Error::Unexpected(self.here()));
        }
        if self.eat(&Tok::Close) {
            return Ok(Vec::new());
        }
        let mut args = vec![self.ternary()?];
        loop {
            match self.peek() {
                Some(Tok::Comma) => {
                    self.at += 1;
                    args.push(self.ternary()?);
                }
                Some(Tok::Close) => {
                    self.at += 1;
                    return Ok(args);
                }
                // an open bracket at the end closes there
                None => return Ok(args),
                Some(_) => return Err(Error::Unexpected(self.here())),
            }
        }
    }

    /// The inside of a bracket just opened, and its `)`; one left open at
    /// the end of the text closes there, as calculators allow.
    fn closed(&mut self) -> Result<Node, Error> {
        if self.peek().is_none() {
            return Err(Error::Unclosed);
        }
        let inner = self.ternary()?;
        match self.peek() {
            Some(Tok::Close) => {
                self.at += 1;
                Ok(inner)
            }
            None => Ok(inner),
            Some(_) => Err(Error::Unexpected(self.here())),
        }
    }
}

/// `v` for the display: twelve significant digits at most, no float noise
/// (`0.1 + 0.2` is `0.3`), the integer part in groups of three; very large
/// and very small numbers in scientific form (`1.5e20`); infinity as its
/// sign.
pub fn format(v: f64) -> String {
    if v.is_infinite() {
        return if v > 0.0 { "\u{221e}" } else { "-\u{221e}" }.into();
    }
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-9..1e15).contains(&a) {
        let s = format!("{v:.10e}");
        let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let mantissa = trim_zeros(mantissa);
        return format!("{mantissa}e{exp}");
    }
    let digits = (11 - a.log10().floor() as i32).clamp(0, 15) as usize;
    let s = format!("{a:.digits$}");
    let s = trim_zeros(&s);
    let (int, frac) = s.split_once('.').map_or((s, None), |(i, f)| (i, Some(f)));
    let mut out = String::new();
    if v < 0.0 && s != "0" {
        out.push('-');
    }
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

#[cfg(test)]
mod tests;
