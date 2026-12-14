//! CSS function syntax and evaluation.
//!
//! This module deliberately separates specified syntax ([`CssExpr`]) from a
//! computed [`rwg_value::Value`]. A `var()` reference or nested `calc()` cannot
//! be reduced while parsing a stylesheet: its value depends on the inheriting
//! element and on the grammar of the property being computed.

use rwg_value::names::ident;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

use rwg_diagnostics::Diagnostics;
use rwg_value::{Angle, AngleUnit, Color, Length, LengthUnit, Value};

use crate::tokenizer::Token;

/// A CSS identifier. Kept as a `String` until the CSS atom table has a
/// compelling shared owner; function registration is not a hot path.
pub type CssIdent = String;

/// A specified CSS component value used by function calls and custom props.
#[derive(Clone, Debug)]
pub enum CssExpr {
    Literal(Value),
    Ident(CssIdent),
    Var {
        name: CssIdent,
        fallback: Option<Box<CssExpr>>,
    },
    Call(CssFunctionCall),
    /// A whitespace-separated run of component values within one (comma-
    /// delimited) function argument - e.g. `red 40%` or `in srgb` in
    /// `color-mix(in srgb, red 40%, blue)` (ADR-0055). Every *other* function
    /// argument in this codebase is a single value, so this is produced only
    /// when a single-value parse of the whole argument fails and splitting
    /// on top-level whitespace finds more than one piece - a function that
    /// wants a compound argument destructures `positional`/`named` directly;
    /// [`CssEvaluator::evaluate`] itself refuses to evaluate one generically
    /// (there's no single `Value` a whitespace list could mean in general).
    List(Vec<CssExpr>),
    /// A `/`, `*`, `+` or `-` standing between the values of a [`List`]:
    /// the slash before a colour's alpha (`lab(60% 30 20 / 50%)`), an
    /// operator inside a nested `calc()` (ADR-0138). Not a value of its own.
    ///
    /// [`List`]: CssExpr::List
    Delim(char),
}

/// Parsed arguments of a function call. Named arguments are an rwg extension
/// (`name: value`) retained for host functions; normal CSS calls only use
/// `positional`.
#[derive(Clone, Debug)]
pub struct CssFunctionCall {
    pub name: CssIdent,
    pub positional: Vec<CssExpr>,
    pub named: Vec<(CssIdent, CssExpr)>,
}

/// The grammar expected by the consuming property or function argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CssExpectedType {
    Any,
    Number,
    Length,
    Percentage,
    Color,
    String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CssFunctionError {
    pub message: String,
}

impl CssFunctionError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for CssFunctionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// So a host's `rwg::register_css_function(..)?` sits beside its other
/// fallible calls in one `Result<_, Box<dyn Error>>`.
impl std::error::Error for CssFunctionError {}

/// A CSS function implementation. The registry and evaluator are UI-thread
/// owned, so functions may capture `Rc` application state; `Send + Sync` is
/// intentionally not required.
pub trait CssFunction {
    /// A colour function's own parser over its argument text (ADR-0138):
    /// `source.text()` is everything between the parentheses, after
    /// `var()` substitution. Called wherever a colour is expected - a
    /// property value or another function's argument
    /// (`color-mix(in srgb, lab(60% 30 20 / 50%), red)`) - before
    /// [`evaluate`](Self::evaluate). `None` (the default) leaves the call to
    /// `evaluate`; `Some(Err(..))` rejects the value, and the message goes
    /// to the document's diagnostics.
    ///
    /// The text is built on the first `text()`, so a function that doesn't
    /// read it costs nothing.
    fn evaluate_color_source(
        &self,
        _source: &CssColorSource<'_>,
    ) -> Option<Result<Color, CssFunctionError>> {
        None
    }

    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError>;
}

/// A shared function is a function: one instance under several names.
impl<T: CssFunction + ?Sized> CssFunction for Rc<T> {
    fn evaluate_color_source(
        &self,
        source: &CssColorSource<'_>,
    ) -> Option<Result<Color, CssFunctionError>> {
        (**self).evaluate_color_source(source)
    }
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        (**self).evaluate(call, evaluator, expected, context)
    }
}

/// The argument text of a colour function call, for
/// [`CssFunction::evaluate_color_source`]: the source as written for a
/// property's own value, the parsed call written back as CSS for a nested
/// one (numbers and units normalized, `px` for pixels). Built on first use.
pub struct CssColorSource<'a> {
    from: SourceFrom<'a>,
    text: OnceCell<String>,
}

enum SourceFrom<'a> {
    Tokens(&'a [Token<'a>]),
    Call(&'a CssFunctionCall, &'a CssEvalContext),
}

impl<'a> CssColorSource<'a> {
    /// The arguments as tokens, between the call's parentheses.
    pub(crate) fn from_tokens(tokens: &'a [Token<'a>]) -> Self {
        Self {
            from: SourceFrom::Tokens(tokens),
            text: OnceCell::new(),
        }
    }

    fn from_call(call: &'a CssFunctionCall, context: &'a CssEvalContext) -> Self {
        Self {
            from: SourceFrom::Call(call, context),
            text: OnceCell::new(),
        }
    }

    /// The argument text, without the function name and parentheses.
    pub fn text(&self) -> &str {
        self.text.get_or_init(|| match self.from {
            SourceFrom::Tokens(tokens) => crate::parser::tokens_to_string(tokens),
            SourceFrom::Call(call, context) => {
                let mut out = String::new();
                write_arguments(call, context, 0, &mut out);
                out
            }
        })
    }
}

/// `call`'s arguments as CSS text, `var()`s replaced from `context` (or by
/// their fallback; one that resolves to neither stays as written, for the
/// function to reject).
fn write_arguments(call: &CssFunctionCall, context: &CssEvalContext, depth: u32, out: &mut String) {
    let mut first = true;
    for arg in &call.positional {
        if !first {
            out.push_str(", ");
        }
        first = false;
        write_expr(arg, context, depth, out);
    }
    for (name, arg) in &call.named {
        if !first {
            out.push_str(", ");
        }
        first = false;
        out.push_str(name);
        out.push_str(": ");
        write_expr(arg, context, depth, out);
    }
}

fn write_expr(expr: &CssExpr, context: &CssEvalContext, depth: u32, out: &mut String) {
    match expr {
        CssExpr::Literal(value) => write_value(value, out),
        CssExpr::Ident(ident) => out.push_str(ident),
        CssExpr::Delim(c) => out.push(*c),
        CssExpr::List(items) => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                write_expr(item, context, depth, out);
            }
        }
        CssExpr::Call(call) => {
            out.push_str(&call.name);
            out.push('(');
            write_arguments(call, context, depth, out);
            out.push(')');
        }
        CssExpr::Var { name, fallback } => {
            // a custom property may name itself: stop expanding after 32
            // levels
            match context.custom(name).or(fallback.as_deref()) {
                Some(value) if depth < 32 => write_expr(value, context, depth + 1, out),
                _ => {
                    out.push_str("var(");
                    out.push_str(name);
                    out.push(')');
                }
            }
        }
    }
}

fn write_value(value: &Value, out: &mut String) {
    let _ = match value {
        Value::Length(v) if v.unit == LengthUnit::Dip => write!(out, "{}px", v.value),
        Value::Length(v) => write!(out, "{v}"),
        Value::Color(c) => write!(out, "#{:02x}{:02x}{:02x}{:02x}", c.r, c.g, c.b, c.a),
        other => write!(out, "{other}"),
    };
}

/// Per-computation environment. `custom` is inherited by the cascade before
/// this evaluator is called.
#[derive(Default)]
pub struct CssEvalContext {
    custom: HashMap<CssIdent, CssExpr>,
}

impl CssEvalContext {
    pub fn with_custom(mut self, name: impl Into<CssIdent>, value: CssExpr) -> Self {
        self.custom.insert(name.into(), value);
        self
    }

    pub fn custom(&self, name: &str) -> Option<&CssExpr> {
        self.custom.get(name)
    }
}

/// A registry stylists share and look in after their own: the host's
/// (ADR-0213). Interior-mutable, so a function registered later reaches
/// every stylist already holding it.
pub type SharedCssFunctions = Rc<std::cell::RefCell<CssFunctionRegistry>>;

/// Function registry local to a stylist/document, with an optional shared
/// one behind it.
#[derive(Clone, Default)]
pub struct CssFunctionRegistry {
    functions: HashMap<CssIdent, Rc<dyn CssFunction>>,
    /// looked in when `functions` has no such name
    shared: Option<SharedCssFunctions>,
}

thread_local! {
    /// The built-in set, built once per thread (it used to be rebuilt for
    /// every colour function a stylesheet contained).
    static STANDARD: Rc<CssFunctionRegistry> = Rc::new(CssFunctionRegistry::new_standard());
    /// The registry property values evaluate functions with right now - see
    /// [`active_registry`] - and where their errors go.
    static ACTIVE: std::cell::RefCell<Option<(Rc<CssFunctionRegistry>, Diagnostics)>> =
        const { std::cell::RefCell::new(None) };
}

/// The registry a property value's functions are evaluated with: a
/// document's own (built-ins plus what its host registered) while the
/// cascade expands a deferred declaration ([`with_active_registry`]),
/// otherwise the standard one - stylesheet parsing is a free function with
/// no document in scope (ADR-0075).
/// Whether `name` is a function of the standard registry (a built-in, not a
/// host's).
pub(crate) fn is_standard(name: &str) -> bool {
    STANDARD.with(|s| s.contains(name))
}

pub(crate) fn active_registry() -> Rc<CssFunctionRegistry> {
    ACTIVE
        .with(|a| a.borrow().as_ref().map(|(r, _)| r.clone()))
        .unwrap_or_else(|| STANDARD.with(Rc::clone))
}

/// Run `f` with `registry` as the [`active_registry`], a failing function
/// call reported to `diagnostics` ([`report_error`]).
pub(crate) fn with_active_registry<R>(
    registry: &Rc<CssFunctionRegistry>,
    diagnostics: &Diagnostics,
    f: impl FnOnce() -> R,
) -> R {
    let prev = ACTIVE.with(|a| a.replace(Some((registry.clone(), diagnostics.clone()))));
    let out = f();
    ACTIVE.with(|a| *a.borrow_mut() = prev);
    out
}

/// `name()` failed while a document's cascade evaluated it: a warning to
/// that document's diagnostics (ADR-0138). Silent while a stylesheet is
/// parsed - a host function is unknown there and evaluated again by the
/// cascade.
pub(crate) fn report_error(name: &str, error: &CssFunctionError) {
    ACTIVE.with(|a| {
        if let Some((_, diagnostics)) = &*a.borrow() {
            diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Warn,
                "css.functions",
                format!("{name}(): {}", error.message),
            ));
        }
    });
}

impl CssFunctionRegistry {
    /// The function registered as `name`, any case: this registry's own,
    /// else the shared one's. A lower-case name (the usual spelling) is
    /// looked up without a copy.
    pub(crate) fn get(&self, name: &str) -> Option<Rc<dyn CssFunction>> {
        let own = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            self.functions.get(name.to_ascii_lowercase().as_str())
        } else {
            self.functions.get(name)
        };
        match own {
            Some(f) => Some(f.clone()),
            None => self.shared.as_ref()?.borrow().get(name),
        }
    }

    /// Look in `shared` for a name this registry doesn't have (ADR-0213).
    pub fn set_shared(&mut self, shared: Option<SharedCssFunctions>) {
        self.shared = shared;
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        name: impl Into<CssIdent>,
        function: impl CssFunction + 'static,
    ) -> Result<(), CssFunctionError> {
        let function: Rc<dyn CssFunction> = Rc::new(function);
        let name = name.into().to_ascii_lowercase();
        if self.functions.contains_key(&name) {
            return Err(CssFunctionError::new(format!(
                "CSS function `{name}` is already registered"
            )));
        }
        self.functions.insert(name, function);
        Ok(())
    }

    /// Whether a function by this (case-insensitive) name is registered.
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn register_builtins(&mut self) {
        for name in ["min", "max", "clamp"] {
            // This cannot conflict because it is only called by `new_standard`.
            self.functions
                .insert(name.into(), Rc::new(NumericBuiltin { name }));
        }
        // ADR-0055: registered here so a *nested* colour function inside
        // color-mix() (`color-mix(in srgb, rgb(255 0 0) 40%, blue)`)
        // resolves through this same registry/evaluator. The top-level
        // `background-color: rgb(...)` grammar keeps using `values.rs`'s
        // own hand-rolled parser unchanged (it already supports the modern
        // space+slash syntax these registry versions don't attempt, see
        // their own doc comments) -- this is additive, not a replacement.
        for name in ["rgb", "rgba"] {
            self.functions.insert(
                name.into(),
                Rc::new(RgbFn {
                    alpha: name == "rgba",
                }),
            );
        }
        for name in ["hsl", "hsla"] {
            self.functions.insert(
                name.into(),
                Rc::new(HslFn {
                    alpha: name == "hsla",
                }),
            );
        }
        for name in ["hsv", "hsva"] {
            self.functions.insert(
                name.into(),
                Rc::new(HsvFn {
                    alpha: name == "hsva",
                }),
            );
        }
        self.functions.insert("color-mix".into(), Rc::new(ColorMix));
    }

    pub fn new_standard() -> Self {
        let mut registry = Self::new();
        registry.register_builtins();
        registry
    }
}

/// Evaluates a specified expression to the shared engine `Value` currency.
pub struct CssEvaluator<'a> {
    registry: &'a CssFunctionRegistry,
    resolving: Vec<CssIdent>,
}

impl<'a> CssEvaluator<'a> {
    pub fn new(registry: &'a CssFunctionRegistry) -> Self {
        Self {
            registry,
            resolving: Vec::new(),
        }
    }

    pub fn evaluate(
        &mut self,
        expr: &CssExpr,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let value = self.evaluate_unchecked(expr, expected, context)?;
        validate_expected(&value, expected)?;
        Ok(value)
    }

    /// [`evaluate`](Self::evaluate) for a parser probing a value's type: a
    /// value of another type is `Ok(None)`, not an error - `outline: 3px
    /// solid AccentColor` tries `sys-color(..)` as a length before a colour
    /// (ADR-0257). Errors inside the expression are still errors.
    pub(crate) fn probe(
        &mut self,
        expr: &CssExpr,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Option<Value>, CssFunctionError> {
        let value = self.evaluate_unchecked(expr, expected, context)?;
        Ok(validate_expected(&value, expected).is_ok().then_some(value))
    }

    fn evaluate_unchecked(
        &mut self,
        expr: &CssExpr,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let value = match expr {
            CssExpr::Literal(value) => value.clone(),
            CssExpr::Ident(ident) => {
                // A bare ident is normally an opaque string (an alignment
                // keyword, a host function's own vocabulary, ...); resolve
                // it as a named colour only where a colour is actually
                // expected, so e.g. a function taking a keyword named
                // "red" elsewhere in the grammar is unaffected.
                if expected == CssExpectedType::Color {
                    if ident.eq_ignore_ascii_case("currentcolor") {
                        return Err(CssFunctionError::new(
                            "currentcolor is not supported inside a nested CSS function",
                        ));
                    }
                    match crate::named_colors::named(ident) {
                        Some(c) => Value::Color(c),
                        None => Value::string(ident),
                    }
                } else {
                    Value::string(ident)
                }
            }
            CssExpr::List(_) => {
                return Err(CssFunctionError::new(
                    "a space-separated list of values isn't valid here",
                ));
            }
            CssExpr::Delim(c) => {
                return Err(CssFunctionError::new(format!("`{c}` isn't a value")));
            }
            CssExpr::Var { name, fallback } => {
                if self.resolving.iter().any(|n| n == name) {
                    return Err(CssFunctionError::new(format!(
                        "cyclic custom property `{name}`"
                    )));
                }
                if let Some(value) = context.custom(name) {
                    self.resolving.push(name.clone());
                    let value = self.evaluate_unchecked(value, expected, context);
                    self.resolving.pop();
                    value?
                } else if let Some(fallback) = fallback {
                    self.evaluate_unchecked(fallback, expected, context)?
                } else {
                    return Err(CssFunctionError::new(format!(
                        "unresolved custom property `{name}`"
                    )));
                }
            }
            CssExpr::Call(call) => {
                let Some(function) = self.registry.get(&call.name) else {
                    return Err(CssFunctionError::new(format!(
                        "unknown CSS function `{}`",
                        call.name
                    )));
                };
                // a colour function may parse its own text (ADR-0138)
                let colour = if matches!(expected, CssExpectedType::Color | CssExpectedType::Any) {
                    function.evaluate_color_source(&CssColorSource::from_call(call, context))
                } else {
                    None
                };
                match colour {
                    Some(colour) => Value::Color(colour?),
                    None => function.evaluate(call, self, expected, context)?,
                }
            }
        };
        Ok(value)
    }

    pub fn required_arg(
        &mut self,
        call: &CssFunctionCall,
        index: usize,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let arg = call.positional.get(index).ok_or_else(|| {
            CssFunctionError::new(format!("{}() requires argument {}", call.name, index + 1))
        })?;
        self.evaluate(arg, expected, context)
    }
}

fn validate_expected(value: &Value, expected: CssExpectedType) -> Result<(), CssFunctionError> {
    let valid = match expected {
        CssExpectedType::Any => true,
        CssExpectedType::Number => {
            matches!(value, Value::Int(_) | Value::Int64(_) | Value::Float(_))
        }
        CssExpectedType::Length => {
            matches!(value, Value::Length(length) if length.unit != LengthUnit::Percent)
        }
        CssExpectedType::Percentage => {
            matches!(value, Value::Length(length) if length.unit == LengthUnit::Percent)
        }
        CssExpectedType::Color => matches!(value, Value::Color(_)),
        CssExpectedType::String => matches!(value, Value::String(_)),
    };
    valid.then_some(()).ok_or_else(|| {
        CssFunctionError::new(format!(
            "expected {expected:?}, got {:?}",
            value.value_type()
        ))
    })
}

struct NumericBuiltin {
    name: &'static str,
}

impl CssFunction for NumericBuiltin {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let values: Result<Vec<_>, _> = call
            .positional
            .iter()
            .map(|arg| evaluator.evaluate(arg, expected, context))
            .collect();
        let values = values?;
        if values.is_empty() {
            return Err(CssFunctionError::new(format!(
                "{}() requires arguments",
                self.name
            )));
        }
        match self.name {
            "min" => choose(values, expected, f64::min),
            "max" => choose(values, expected, f64::max),
            "clamp" => {
                if values.len() != 3 {
                    return Err(CssFunctionError::new(
                        "clamp() requires exactly 3 arguments",
                    ));
                }
                let lo = scalar(&values[0])?;
                let val = scalar(&values[1])?;
                let hi = scalar(&values[2])?;
                // CSS clamp(MIN, VAL, MAX) is defined as max(MIN, min(VAL, MAX))
                // -- total over all real inputs, including an inverted MIN >
                // MAX (degenerates to MIN, per spec). `f64::clamp` instead
                // *panics* if min > max, which a MIN/MAX pair computed from
                // author values (not a fixed constant) can't rule out.
                replace_scalar(&values[1], lo.max(val.min(hi)))
            }
            _ => unreachable!(),
        }
    }
}

fn scalar(value: &Value) -> Result<f64, CssFunctionError> {
    value
        .as_f64()
        .ok_or_else(|| CssFunctionError::new("function expects a numeric value"))
}

fn replace_scalar(template: &Value, value: f64) -> Result<Value, CssFunctionError> {
    Ok(match template {
        Value::Int(_) | Value::Int64(_) | Value::Float(_) => Value::Float(value),
        Value::Length(length) => Value::Length(Length::new(value as f32, length.unit)),
        _ => return Err(CssFunctionError::new("function expects comparable values")),
    })
}

fn choose(
    values: Vec<Value>,
    _expected: CssExpectedType,
    op: fn(f64, f64) -> f64,
) -> Result<Value, CssFunctionError> {
    let first = values
        .first()
        .ok_or_else(|| CssFunctionError::new("function requires arguments"))?;
    let first_type = first.value_type();
    if values.iter().any(|value| value.value_type() != first_type) {
        return Err(CssFunctionError::new(
            "function arguments must have identical types",
        ));
    }
    // lengths compare only in one unit: `max(10px, 2em)` can't be decided
    // without resolving `em`, so it's an error rather than "10px wins"
    if let Value::Length(length) = first
        && values
            .iter()
            .any(|v| !matches!(v, Value::Length(other) if other.unit == length.unit))
    {
        return Err(CssFunctionError::new(
            "length arguments must share one unit",
        ));
    }
    let value = values
        .iter()
        .skip(1)
        .try_fold(scalar(first)?, |acc, value| Ok(op(acc, scalar(value)?)))?;
    replace_scalar(first, value)
}

// ---------------------------------------------------------------------------
// Colour functions (ADR-0055) -- registry-based `rgb`/`hsl`/`hsv` (comma
// syntax only, see their own doc comments) and `color-mix()`.
// ---------------------------------------------------------------------------

/// One colour channel: a bare number is `0..255`, a percentage is `0%..100%`
/// of that same range. Shared shape for every rgb-style channel argument.
fn channel_0_255(
    evaluator: &mut CssEvaluator<'_>,
    expr: &CssExpr,
    context: &CssEvalContext,
) -> Result<f32, CssFunctionError> {
    match evaluator.evaluate(expr, CssExpectedType::Any, context)? {
        Value::Length(p) if p.unit == LengthUnit::Percent => Ok(p.value / 100.0 * 255.0),
        other => other
            .as_f64()
            .map(|v| v as f32)
            .ok_or_else(|| CssFunctionError::new("expected a number or a percentage")),
    }
}

/// A hue argument: a bare number is degrees directly. Unlike a colour
/// channel, a hue percentage isn't accepted here (kept a plain number, for
/// simplicity, in both `hsl()` and `hsv()` -- the original hand-rolled
/// `hsv()` allowed hue-as-percentage-of-360 as an undocumented extra, which
/// this registry version doesn't replicate).
fn hue_degrees(
    evaluator: &mut CssEvaluator<'_>,
    expr: &CssExpr,
    context: &CssEvalContext,
) -> Result<f32, CssFunctionError> {
    match evaluator.evaluate(expr, CssExpectedType::Any, context)? {
        Value::Float(v) => Ok(v as f32),
        Value::Int(v) => Ok(v as f32),
        Value::Int64(v) => Ok(v as f32),
        _ => Err(CssFunctionError::new(
            "expected a hue in degrees (a plain number)",
        )),
    }
}

/// An alpha channel argument: a bare number is `0..1`, a percentage is
/// `0%..100%` -- both map to `0..255`.
fn alpha_0_255(
    evaluator: &mut CssEvaluator<'_>,
    expr: &CssExpr,
    context: &CssEvalContext,
) -> Result<u8, CssFunctionError> {
    let a = match evaluator.evaluate(expr, CssExpectedType::Any, context)? {
        Value::Length(p) if p.unit == LengthUnit::Percent => p.value / 100.0 * 255.0,
        other => {
            other
                .as_f64()
                .ok_or_else(|| CssFunctionError::new("expected a number or a percentage"))?
                as f32
                * 255.0
        }
    };
    Ok(a.round().clamp(0.0, 255.0) as u8)
}

/// `rgb()`/`rgba()` - comma syntax only (`rgb(r, g, b)`, `rgb(r, g, b, a)`).
/// The modern space+slash form (`rgb(r g b / a)`) is only recognized by
/// `values.rs`'s original hand-rolled parser (used for every top-level
/// `background-color`/`color` declaration); this registry entry exists so a
/// colour function *nested* inside another registered one (`color-mix()`)
/// has something to call - a documented v1 gap, not a silent omission.
struct RgbFn {
    alpha: bool,
}

impl CssFunction for RgbFn {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        _expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let want = if self.alpha { 4 } else { 3 };
        if call.positional.len() != want {
            return Err(CssFunctionError::new(format!(
                "{}() requires {want} comma-separated arguments",
                call.name
            )));
        }
        let ch = |i: usize, e: &mut CssEvaluator<'_>| {
            channel_0_255(e, &call.positional[i], context)
                .map(|v| v.round().clamp(0.0, 255.0) as u8)
        };
        let (r, g, b) = (ch(0, evaluator)?, ch(1, evaluator)?, ch(2, evaluator)?);
        let a = if self.alpha {
            alpha_0_255(evaluator, &call.positional[3], context)?
        } else {
            255
        };
        Ok(Value::Color(Color::rgba(r, g, b, a)))
    }
}

/// `hsl()`/`hsla()` - comma syntax only, see [`RgbFn`]'s doc comment.
struct HslFn {
    alpha: bool,
}

impl CssFunction for HslFn {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        _expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let want = if self.alpha { 4 } else { 3 };
        if call.positional.len() != want {
            return Err(CssFunctionError::new(format!(
                "{}() requires {want} comma-separated arguments",
                call.name
            )));
        }
        let h = hue_degrees(evaluator, &call.positional[0], context)?;
        let pct = |i: usize, e: &mut CssEvaluator<'_>| -> Result<f32, CssFunctionError> {
            match e.evaluate(&call.positional[i], CssExpectedType::Percentage, context)? {
                Value::Length(p) if p.unit == LengthUnit::Percent => Ok(p.value / 100.0),
                _ => unreachable!("validate_expected already enforced Percentage"),
            }
        };
        let s = pct(1, evaluator)?;
        let l = pct(2, evaluator)?;
        let a = if self.alpha {
            alpha_0_255(evaluator, &call.positional[3], context)?
        } else {
            255
        };
        let (r, g, b) = crate::values::hsl_to_rgb(h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
        Ok(Value::Color(Color::rgba(r, g, b, a)))
    }
}

/// `hsv()`/`hsva()` - an rwg extension (not standard CSS, same as
/// `values.rs`'s original), comma syntax only.
struct HsvFn {
    alpha: bool,
}

impl CssFunction for HsvFn {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        _expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let want = if self.alpha { 4 } else { 3 };
        if call.positional.len() != want {
            return Err(CssFunctionError::new(format!(
                "{}() requires {want} comma-separated arguments",
                call.name
            )));
        }
        let h = hue_degrees(evaluator, &call.positional[0], context)?;
        let pct = |i: usize, e: &mut CssEvaluator<'_>| -> Result<f32, CssFunctionError> {
            match e.evaluate(&call.positional[i], CssExpectedType::Percentage, context)? {
                Value::Length(p) if p.unit == LengthUnit::Percent => Ok(p.value / 100.0),
                _ => unreachable!("validate_expected already enforced Percentage"),
            }
        };
        let s = pct(1, evaluator)?.clamp(0.0, 1.0);
        let v = pct(2, evaluator)?.clamp(0.0, 1.0);
        let a = if self.alpha {
            alpha_0_255(evaluator, &call.positional[3], context)?
        } else {
            255
        };
        let (r, g, b) = crate::values::hsv_to_rgb(h, s, v);
        Ok(Value::Color(Color::rgba(r, g, b, a)))
    }
}

/// `color-mix(in <space>, <color> <percentage>?, <color> <percentage>?)`
/// (ADR-0055). Only `in srgb` is implemented - this engine has no other
/// colour space (no oklab/oklch/linear-sRGB anywhere), so any other space
/// name is a clear error rather than a silent, wrong mix. Interpolation
/// reuses `Color::lerp` (straight, non-premultiplied per-channel sRGB -
/// the same simplification every other colour interpolation in this
/// codebase already makes, not something special-cased here).
struct ColorMix;

impl CssFunction for ColorMix {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        _expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        let [space, first, second] = call.positional.as_slice() else {
            return Err(CssFunctionError::new(
                "color-mix() requires `in <space>, <color> <percentage>?, <color> <percentage>?`",
            ));
        };
        let CssExpr::List(space_parts) = space else {
            return Err(CssFunctionError::new(
                "color-mix() must start with `in <color-space>`",
            ));
        };
        let [CssExpr::Ident(in_kw), CssExpr::Ident(space_name)] = space_parts.as_slice() else {
            return Err(CssFunctionError::new(
                "color-mix() must start with `in <color-space>`",
            ));
        };
        if !in_kw.eq_ignore_ascii_case("in") {
            return Err(CssFunctionError::new("color-mix() must start with `in`"));
        }
        if !space_name.eq_ignore_ascii_case("srgb") {
            return Err(CssFunctionError::new(format!(
                "color-mix(): unsupported colour space `{space_name}` (only `srgb` is implemented)"
            )));
        }

        let (c1, p1) = color_and_optional_percent(first, evaluator, context)?;
        let (c2, p2) = color_and_optional_percent(second, evaluator, context)?;
        let (w1, w2, alpha_mult) = resolve_mix_weights(p1, p2)?;
        let _ = w1; // only w2 is needed by the single-parameter shape
        // premultiplied, as CSS Color 5 mixes: `transparent` fades, it
        // doesn't darken
        let mut mixed = c1.mix_premultiplied(c2, w2);
        mixed.a = (mixed.a as f32 * alpha_mult).round().clamp(0.0, 255.0) as u8;
        Ok(Value::Color(mixed))
    }
}

/// One `color-mix()` colour argument: either a bare `<color>`, or a
/// `<color> <percentage>` pair (parsed as a two-item [`CssExpr::List`] by
/// the generic argument parser, since it's a whitespace-separated pair
/// within one comma-delimited argument).
fn color_and_optional_percent(
    expr: &CssExpr,
    evaluator: &mut CssEvaluator<'_>,
    context: &CssEvalContext,
) -> Result<(Color, Option<f32>), CssFunctionError> {
    let (color_expr, pct_expr) = match expr {
        CssExpr::List(items) if items.len() == 2 => (&items[0], Some(&items[1])),
        CssExpr::List(items) if items.len() == 1 => (&items[0], None),
        other => (other, None),
    };
    let color = match evaluator.evaluate(color_expr, CssExpectedType::Color, context)? {
        Value::Color(c) => c,
        _ => unreachable!("validate_expected already enforced Color"),
    };
    let pct = match pct_expr {
        Some(p) => match evaluator.evaluate(p, CssExpectedType::Percentage, context)? {
            Value::Length(p) if p.unit == LengthUnit::Percent => Some(p.value),
            _ => unreachable!("validate_expected already enforced Percentage"),
        },
        None => None,
    };
    Ok((color, pct))
}

/// CSS Color 5's `color-mix()` percentage normalization: missing percentages
/// default so the two sum to 100%; if the given ones don't sum to 100%
/// (and aren't both zero), they're scaled proportionally so they do, and if
/// their sum was *under* 100%, the mixed result's alpha is scaled down by
/// that same shortfall (e.g. two 20% weights mix as if 40%/60%, but the
/// result is only 40% as opaque as a plain 40/60 mix would be).
/// Returns `(weight toward colour 1, weight toward colour 2, alpha
/// multiplier)`, each already normalized to `0.0..=1.0`.
fn resolve_mix_weights(
    p1: Option<f32>,
    p2: Option<f32>,
) -> Result<(f32, f32, f32), CssFunctionError> {
    if p1.is_some_and(|p| !(0.0..=100.0).contains(&p))
        || p2.is_some_and(|p| !(0.0..=100.0).contains(&p))
    {
        return Err(CssFunctionError::new(
            "color-mix() percentages must be between 0% and 100%",
        ));
    }
    let (mut w1, mut w2) = match (p1, p2) {
        (None, None) => (50.0, 50.0),
        (Some(a), None) => (a, 100.0 - a),
        (None, Some(b)) => (100.0 - b, b),
        (Some(a), Some(b)) => (a, b),
    };
    let sum = w1 + w2;
    if sum <= 0.0 {
        return Err(CssFunctionError::new(
            "color-mix() percentages must not both be zero",
        ));
    }
    let alpha_mult = (sum / 100.0).min(1.0);
    if sum != 100.0 {
        w1 = w1 / sum * 100.0;
        w2 = w2 / sum * 100.0;
    }
    Ok((w1 / 100.0, w2 / 100.0, alpha_mult))
}

/// Parse one component value. It intentionally accepts only a complete value;
/// property parsers retain ownership of their multi-value grammars.
pub fn parse_expr(tokens: &[Token<'_>]) -> Result<CssExpr, CssFunctionError> {
    let tokens = trim(tokens);
    if let Some(Token::Function(name)) = tokens.first() {
        if !matches!(tokens.last(), Some(Token::RParen)) {
            return Err(CssFunctionError::new(format!("unterminated {}()", name)));
        }
        let name = name.to_string();
        let args = split_arguments(&tokens[1..tokens.len() - 1])?;
        if name.eq_ignore_ascii_case(ident::VAR) {
            let Some(name) = args.first() else {
                return Err(CssFunctionError::new(
                    "var() requires a custom property name",
                ));
            };
            let CssExpr::Ident(name) = parse_expr(name)? else {
                return Err(CssFunctionError::new(
                    "var() requires a custom property name",
                ));
            };
            if !name.starts_with("--") {
                return Err(CssFunctionError::new("var() name must start with `--`"));
            }
            let fallback = args
                .get(1)
                .map(|arg| parse_expr(arg))
                .transpose()?
                .map(Box::new);
            if args.len() > 2 {
                return Err(CssFunctionError::new("var() accepts at most two arguments"));
            }
            return Ok(CssExpr::Var { name, fallback });
        }
        let mut positional = Vec::new();
        let mut named = Vec::new();
        for arg in args {
            let arg = trim(arg);
            if let Some((name, value)) = split_named_argument(arg) {
                named.push((name, parse_component_list(value)?));
            } else {
                positional.push(parse_component_list(arg)?);
            }
        }
        return Ok(CssExpr::Call(CssFunctionCall {
            name,
            positional,
            named,
        }));
    }
    let [token] = tokens else {
        return Err(CssFunctionError::new("expected one CSS component value"));
    };
    match token {
        Token::Number { value, .. } => Ok(CssExpr::Literal(Value::Float(*value))),
        Token::Percentage(value) => Ok(CssExpr::Literal(Value::percent(*value as f32))),
        Token::Dimension { value, unit } => parse_dimension(*value as f32, unit),
        Token::Ident(value) => Ok(CssExpr::Ident(value.to_string())),
        Token::Hash { name, .. } => crate::values::parse_hex(name)
            .map(|c| CssExpr::Literal(Value::Color(c)))
            .ok_or_else(|| CssFunctionError::new(format!("invalid hex colour `#{name}`"))),
        _ => Err(CssFunctionError::new("unsupported CSS component value")),
    }
}

/// As [`parse_expr`], but a whole (comma-delimited) argument that doesn't
/// reduce to one component value is retried as a whitespace-separated
/// [`CssExpr::List`] before giving up - e.g. `red 40%` or `in srgb`
/// (ADR-0055). `parse_expr` itself keeps its stricter "exactly one value"
/// contract for every existing caller (a bare top-level expression, `var()`'s
/// own name/fallback): this is intentionally a separate, narrower entry
/// point used only for a normal function call's own argument list.
fn parse_component_list(tokens: &[Token<'_>]) -> Result<CssExpr, CssFunctionError> {
    let tokens = trim(tokens);
    match parse_expr(tokens) {
        Ok(expr) => Ok(expr),
        Err(single_value_err) => {
            let parts = split_whitespace_components(tokens);
            if parts.len() <= 1 {
                return Err(single_value_err);
            }
            let items: Result<Vec<CssExpr>, _> = parts
                .into_iter()
                .map(|part| match part {
                    [Token::Delim(c @ ('/' | '*' | '+' | '-'))] => Ok(CssExpr::Delim(*c)),
                    _ => parse_expr(part),
                })
                .collect();
            Ok(CssExpr::List(items?))
        }
    }
}

/// Split on top-level (paren/bracket-depth-0) whitespace runs - the
/// component-value boundary within one function argument, as opposed to
/// [`split_arguments`]'s top-level commas between arguments. A top-level
/// `/` or `*` is a part of its own, spaced or not (`20/50%`, ADR-0138).
fn split_whitespace_components<'a, 'i>(tokens: &'a [Token<'i>]) -> Vec<&'a [Token<'i>]> {
    let mut parts = Vec::new();
    let (mut start, mut depth) = (0usize, 0i32);
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Function(_) | Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => depth -= 1,
            Token::Whitespace if depth == 0 => {
                if i > start {
                    parts.push(&tokens[start..i]);
                }
                start = i + 1;
            }
            Token::Delim('/' | '*') if depth == 0 => {
                if i > start {
                    parts.push(&tokens[start..i]);
                }
                parts.push(&tokens[i..=i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < tokens.len() {
        parts.push(&tokens[start..]);
    }
    parts
}

fn split_arguments<'a, 'i>(
    tokens: &'a [Token<'i>],
) -> Result<Vec<&'a [Token<'i>]>, CssFunctionError> {
    let mut args = Vec::new();
    let (mut start, mut depth) = (0, 0i32);
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Function(_) | Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => depth -= 1,
            Token::Comma if depth == 0 => {
                args.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
        if depth < 0 {
            return Err(CssFunctionError::new("unbalanced CSS function argument"));
        }
    }
    if depth != 0 {
        return Err(CssFunctionError::new("unbalanced CSS function argument"));
    }
    if !tokens.is_empty() {
        args.push(&tokens[start..]);
    }
    Ok(args)
}

fn split_named_argument<'a, 'i>(tokens: &'a [Token<'i>]) -> Option<(String, &'a [Token<'i>])> {
    let first = tokens
        .iter()
        .position(|token| !matches!(token, Token::Whitespace))?;
    let Token::Ident(name) = &tokens[first] else {
        return None;
    };
    let colon = tokens[first + 1..]
        .iter()
        .position(|token| !matches!(token, Token::Whitespace))?
        + first
        + 1;
    if !matches!(tokens[colon], Token::Colon) {
        return None;
    }
    Some((name.to_string(), &tokens[colon + 1..]))
}

fn trim<'a, 'i>(tokens: &'a [Token<'i>]) -> &'a [Token<'i>] {
    let first = tokens
        .iter()
        .position(|token| !matches!(token, Token::Whitespace))
        .unwrap_or(tokens.len());
    let last = tokens
        .iter()
        .rposition(|token| !matches!(token, Token::Whitespace))
        .map_or(first, |index| index + 1);
    &tokens[first..last]
}

fn parse_dimension(value: f32, unit: &str) -> Result<CssExpr, CssFunctionError> {
    // a hue and other angles (ADR-0138)
    let angle = match unit.to_ascii_lowercase().as_str() {
        "deg" => Some(AngleUnit::Deg),
        "rad" => Some(AngleUnit::Rad),
        "grad" => Some(AngleUnit::Grad),
        "turn" => Some(AngleUnit::Turn),
        _ => None,
    };
    if let Some(unit) = angle {
        return Ok(CssExpr::Literal(Value::Angle(Angle::new(
            value as f64,
            unit,
        ))));
    }
    let unit = match unit.to_ascii_lowercase().as_str() {
        "px" => LengthUnit::Dip,
        "dip" => LengthUnit::Dip,
        ident::EM => LengthUnit::Em,
        "rem" => LengthUnit::Rem,
        "ex" => LengthUnit::Ex,
        "ch" => LengthUnit::Ch,
        "vw" => LengthUnit::Vw,
        "vh" => LengthUnit::Vh,
        "vmin" => LengthUnit::Vmin,
        "vmax" => LengthUnit::Vmax,
        "cqw" => LengthUnit::Cqw,
        "cqh" => LengthUnit::Cqh,
        "cqi" => LengthUnit::Cqi,
        "cqb" => LengthUnit::Cqb,
        "cqmin" => LengthUnit::Cqmin,
        "cqmax" => LengthUnit::Cqmax,
        "pt" => LengthUnit::Pt,
        "pc" => LengthUnit::Pc,
        "in" => LengthUnit::In,
        "cm" => LengthUnit::Cm,
        "mm" => LengthUnit::Mm,
        other => return Err(CssFunctionError::new(format!("unknown CSS unit `{other}`"))),
    };
    Ok(CssExpr::Literal(Value::Length(Length::new(value, unit))))
}

#[cfg(test)]
mod tests;
