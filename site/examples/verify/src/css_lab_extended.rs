//! Stage two: absolute Lab syntax, alpha, missing channels and channel math.
use rwg::css::{
    CssColorSource, CssEvalContext, CssEvaluator, CssExpectedType, CssFunction,
    CssFunctionCall, CssFunctionError,
};
use rwg::{Color, Value};
use rwg_css::tokenizer::{Token, tokenize};

pub struct ExtendedLab;

/// Keep missing channels distinct from explicit zero until color resolution.
#[derive(Debug, PartialEq)]
pub struct LabColor {
    pub l: Option<f64>,
    pub a: Option<f64>,
    pub b: Option<f64>,
    pub alpha: Option<f64>,
}

impl LabColor {
    pub fn to_srgb(&self) -> Color {
        let l = self.l.unwrap_or(0.0).clamp(0.0, 100.0);
        let mut color = if l >= 100.0 {
            Color::WHITE
        } else if l <= 0.0 {
            Color::BLACK
        } else {
            super::css_lab::lab_to_srgb(
                l,
                self.a.unwrap_or(0.0),
                self.b.unwrap_or(0.0),
            )
        };
        color.a =
            (self.alpha.unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8;
        color
    }
}

impl CssFunction for ExtendedLab {
    fn evaluate_color_source(
        &self,
        source: &CssColorSource<'_>,
    ) -> Option<Result<Color, CssFunctionError>> {
        Some(parse_lab_arguments(source.text()).map(|lab| lab.to_srgb()))
    }

    fn evaluate(
        &self,
        _: &CssFunctionCall,
        _: &mut CssEvaluator<'_>,
        _: CssExpectedType,
        _: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        Err(CssFunctionError::new(
            "ExtendedLab uses the color source parser",
        ))
    }
}

/// The outer `lab(` and `)` have already been consumed by rwg.
pub fn parse_lab_arguments(source: &str) -> Result<LabColor, CssFunctionError> {
    let tokens = tokenize(source);
    let mut parser = Channels {
        tokens: &tokens,
        pos: 0,
        depth: 0,
    };
    let l = parser.channel(1.0)?;
    parser.require_space()?;
    let a = parser.channel(1.25)?;
    parser.require_space()?;
    let b = parser.channel(1.25)?;
    parser.space();
    let alpha = if parser.take_delim('/') {
        parser.space();
        parser.channel(0.01)?
    } else {
        Some(1.0)
    };
    parser.space();
    if parser.pos != tokens.len() {
        return Err(error("unexpected input after lab() channels"));
    }
    Ok(LabColor { l, a, b, alpha })
}

fn error(message: &str) -> CssFunctionError {
    CssFunctionError::new(message)
}

struct Channels<'a, 'i> {
    tokens: &'a [Token<'i>],
    pos: usize,
    depth: usize,
}

impl Channels<'_, '_> {
    fn space(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.tokens.get(self.pos), Some(Token::Whitespace)) {
            self.pos += 1;
        }
        self.pos != start
    }

    fn require_space(&mut self) -> Result<(), CssFunctionError> {
        if self.space() {
            Ok(())
        } else {
            Err(error("separate Lab channels with whitespace"))
        }
    }

    fn take_delim(&mut self, expected: char) -> bool {
        let token = self.tokens.get(self.pos);
        if matches!(token, Some(Token::Delim(c)) if *c == expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn channel(&mut self, scale: f64) -> Result<Option<f64>, CssFunctionError> {
        self.space();
        let none = |s: &str| s.eq_ignore_ascii_case("none");
        if matches!(self.tokens.get(self.pos), Some(Token::Ident(s)) if none(s))
        {
            self.pos += 1;
            return Ok(None);
        }
        if !matches!(
            self.tokens.get(self.pos),
            Some(
                Token::Number { .. }
                    | Token::Percentage(_)
                    | Token::Function(_)
            )
        ) {
            return Err(error(
                "expected a channel number, percentage, none or math function",
            ));
        }
        let value = self.atom(scale)?;
        if value.is_finite() {
            Ok(Some(value))
        } else {
            Err(error("non-finite Lab channel"))
        }
    }

    fn atom(&mut self, scale: f64) -> Result<f64, CssFunctionError> {
        let token = self
            .tokens
            .get(self.pos)
            .ok_or_else(|| error("missing channel value"))?
            .clone();
        self.pos += 1;
        match token {
            Token::Number { value, .. } => Ok(value),
            Token::Percentage(value) => Ok(value * scale),
            Token::Function(name) => self.function(&name, scale),
            Token::LParen => {
                self.enter()?;
                let result = self.sum(scale)?;
                self.close()?;
                self.depth -= 1;
                Ok(result)
            }
            Token::Delim('+') => self.atom(scale),
            Token::Delim('-') => self.atom(scale).map(|n| -n),
            _ => Err(error(
                "expected a channel number, percentage or math function",
            )),
        }
    }

    fn enter(&mut self) -> Result<(), CssFunctionError> {
        self.depth += 1;
        if self.depth > 32 {
            Err(error("Lab math nesting exceeds 32"))
        } else {
            Ok(())
        }
    }

    fn close(&mut self) -> Result<(), CssFunctionError> {
        self.space();
        if matches!(self.tokens.get(self.pos), Some(Token::RParen)) {
            self.pos += 1;
            Ok(())
        } else {
            Err(error("expected closing parenthesis"))
        }
    }

    fn function(
        &mut self,
        name: &str,
        scale: f64,
    ) -> Result<f64, CssFunctionError> {
        self.enter()?;
        self.space();
        let mut args = vec![self.sum(scale)?];
        loop {
            self.space();
            if !matches!(self.tokens.get(self.pos), Some(Token::Comma)) {
                break;
            }
            self.pos += 1;
            self.space();
            args.push(self.sum(scale)?);
        }
        self.close()?;
        self.depth -= 1;
        match (name.to_ascii_lowercase().as_str(), args.as_slice()) {
            ("calc", [n]) => Ok(*n),
            ("min", _) => Ok(args.into_iter().fold(f64::INFINITY, f64::min)),
            ("max", _) => {
                Ok(args.into_iter().fold(f64::NEG_INFINITY, f64::max))
            }
            ("clamp", [lo, value, hi]) => Ok(lo.max(value.min(*hi))),
            _ => Err(error("supported channel math: calc, min, max and clamp")),
        }
    }

    fn sum(&mut self, scale: f64) -> Result<f64, CssFunctionError> {
        self.space();
        let mut value = self.product(scale)?;
        loop {
            let before = self.pos;
            let has_space = self.space();
            let subtract = if self.take_delim('+') {
                false
            } else if self.take_delim('-') {
                true
            } else {
                self.pos = before;
                break;
            };
            // CSS binary + and - require surrounding whitespace.
            if !has_space || !self.space() {
                return Err(error("put spaces around + and -"));
            }
            let rhs = self.product(scale)?;
            value = if subtract { value - rhs } else { value + rhs };
        }
        Ok(value)
    }

    fn product(&mut self, scale: f64) -> Result<f64, CssFunctionError> {
        self.space();
        let mut value = self.atom(scale)?;
        loop {
            let before = self.pos;
            self.space();
            let divide = if self.take_delim('*') {
                false
            } else if self.take_delim('/') {
                true
            } else {
                self.pos = before;
                break;
            };
            self.space();
            let rhs = self.atom(scale)?;
            if divide && rhs == 0.0 {
                return Err(error("division by zero"));
            }
            value = if divide { value / rhs } else { value * rhs };
        }
        Ok(value)
    }
}
