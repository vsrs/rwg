use super::*;

fn value(s: &str) -> Result<f64, Error> {
    Expr::parse(s)?.value()
}

fn shown(s: &str) -> String {
    format(value(s).unwrap())
}

fn near(s: &str, want: f64) {
    let v = value(s).unwrap();
    assert!((v - want).abs() < 1e-9, "{s} = {v}, not {want}");
}

#[test]
fn precedence() {
    assert_eq!(value("1+2*3"), Ok(7.0));
    assert_eq!(value("(1+2)*3"), Ok(9.0));
    assert_eq!(value("10-4-3"), Ok(3.0));
    assert_eq!(value("2^3^2"), Ok(512.0));
    assert_eq!(value("-2^2"), Ok(-4.0));
    assert_eq!(value("2^-1"), Ok(0.5));
    assert_eq!(value("x^-2").ok(), None);
    assert_eq!(value("8/2/2"), Ok(2.0));
    assert_eq!(value("--3"), Ok(3.0));
}

#[test]
fn implied_multiplication() {
    assert_eq!(value("2(3+4)"), Ok(14.0));
    assert_eq!(value("(1+1)(2+2)"), Ok(8.0));
    assert_eq!(shown("2pi"), shown("2*pi"));
    let f = Expr::parse("2x+1").unwrap();
    assert!(f.uses_x());
    assert_eq!(f.at(3.0), 7.0);
    assert_eq!(Expr::parse("xsin(x)").unwrap().at(0.0), 0.0);
    assert_eq!(Expr::parse("3(x+1)").unwrap().at(1.0), 6.0);
    // `e` after a number is an exponent only with digits after it
    assert_eq!(value("2e3"), Ok(2000.0));
    assert_eq!(
        value("2.5e\u{2212}3"),
        Ok(0.0025),
        "the display's minus too"
    );
    assert_eq!(shown("2e"), shown("2*e"));
}

#[test]
fn percent_and_remainder() {
    assert_eq!(value("50%"), Ok(0.5));
    assert_eq!(value("200*10%"), Ok(20.0));
    assert_eq!(value("10%+1"), Ok(1.1));
    assert_eq!(value("7%3"), Ok(1.0));
    assert_eq!(value("7 % (1+1)"), Ok(1.0));
    // the divisor's sign
    assert_eq!(value("-7%3"), Ok(2.0));
    assert_eq!(value("mod(-7, 3)"), Ok(2.0));
    assert_eq!(value("5 % 0"), Err(Error::DivisionByZero));
}

#[test]
fn variable_degree_and_base() {
    near("root(81, 4)", 3.0);
    near("root(-32, 5)", -2.0);
    near("root(16, -2)", 0.25);
    near("log(8, 2)", 3.0);
    assert_eq!(Expr::parse("root(x, 3)").unwrap().at(-27.0), -3.0);
    for expr in ["root(-4, 2)", "root(1, 0)", "log(8, 1)", "log(8, -2)"] {
        assert!(value(expr).is_err(), "{expr}");
    }
}

#[test]
fn functions() {
    assert_eq!(value("5!"), Ok(120.0));
    near("2.5!", 3.323_350_970_447_843);
    assert_eq!(value("sqrt(16)"), Ok(4.0));
    assert_eq!(value("\u{221a}16+1"), Ok(5.0));
    assert_eq!(value("sqrt 9"), Ok(3.0));
    assert_eq!(shown("sin 2"), shown("sin(2)"));
    assert_eq!(Expr::parse("sinx").unwrap().at(1.0), 1f64.sin());
    // the factor only: `sin x + 1` is `sin(x) + 1`
    assert_eq!(Expr::parse("sin x+1").unwrap().at(0.0), 1.0);
    assert_eq!(shown("sin(pi/2)"), "1");
    assert_eq!(shown("log(1000)"), "3");
    near("log(8, 2)", 3.0);
    assert_eq!(value("log10(100)"), Ok(2.0));
    assert_eq!(value("log2(8)"), Ok(3.0));
    assert_eq!(shown("ln(e)"), "1");
    near("atan2(1, 1)", PI / 4.0);
    near("sinh(1)", 1f64.sinh());
    near("asinh(sinh(0.5))", 0.5);
    near("acosh(cosh(2))", 2.0);
    near("atanh(tanh(0.3))", 0.3);
    assert_eq!(value("cbrt(27)"), Ok(3.0));
    assert_eq!(value("pow(2, 10)"), Ok(1024.0));
    near("expm1(1e-10)", 1e-10);
    near("log1p(1e-10)", 1e-10);
    assert_eq!(value("floor(-2.5)"), Ok(-3.0));
    assert_eq!(value("ceil(-2.5)"), Ok(-2.0));
    assert_eq!(value("round(2.5)"), Ok(3.0));
    assert_eq!(value("trunc(-2.7)"), Ok(-2.0));
    assert_eq!(value("abs(-3)"), Ok(3.0));
    assert_eq!(value("sign(-2)"), Ok(-1.0));
    assert_eq!(value("sign(0)"), Ok(0.0));
    assert_eq!(value("min(3, 1, 2)"), Ok(1.0));
    assert_eq!(value("max(0, -1)"), Ok(0.0));
    assert_eq!(value("clamp(5, 0, 3)"), Ok(3.0));
    assert_eq!(value("hypot(3, 4)"), Ok(5.0));
    // the keypad's signs
    assert_eq!(value("6\u{d7}7\u{2212}2\u{f7}2"), Ok(41.0));
    assert_eq!(shown("2\u{3c0}"), shown("2pi"));
    assert_eq!(shown("\u{3c4}"), shown("2pi"));
}

#[test]
fn extended_functions() {
    near("erf(1)", 0.842_700_792_949_714_9);
    near("erfc(1)", 0.157_299_207_050_285_1);
    near("gamma(5)", 24.0);
    near("gamma(0.5)", PI.sqrt());
    near("lgamma(10)", 362_880f64.ln());
    assert_eq!(value("factorial(5)"), Ok(120.0));
    assert_eq!(value("nCr(5, 2)"), Ok(10.0));
    assert_eq!(value("ncr(52, 5)"), Ok(2_598_960.0));
    assert_eq!(value("nPr(5, 2)"), Ok(20.0));
    assert_eq!(value("ncr(2, 5)"), Err(Error::Undefined));
    assert_eq!(value("lerp(2, 4, 0.25)"), Ok(2.5));
    assert_eq!(value("smoothstep(0, 1, 0.5)"), Ok(0.5));
    assert_eq!(value("smoothstep(0, 1, 2)"), Ok(1.0));
    assert_eq!(value("step(0, -1)"), Ok(0.0));
    assert_eq!(value("step(0, 0)"), Ok(1.0));
    assert_eq!(value("fract(-1.25)"), Ok(0.75));
    assert_eq!(value("sawtooth(0)"), Ok(0.0));
    near("sawtooth(pi/2)", 0.5);
    assert_eq!(value("squarewave(1)"), Ok(1.0));
    assert_eq!(value("squarewave(-1)"), Ok(-1.0));
    for _ in 0..100 {
        let r = value("random()").unwrap();
        assert!((0.0..1.0).contains(&r));
        let r = value("random(5, 6)").unwrap();
        assert!((5.0..6.0).contains(&r));
        assert!(value("normal(10, 2)").unwrap().is_finite());
    }
}

#[test]
fn comparisons_and_conditions() {
    assert_eq!(value("2 > 1"), Ok(1.0));
    assert_eq!(value("2 <= 1"), Ok(0.0));
    assert_eq!(value("1+1 == 2"), Ok(1.0));
    assert_eq!(value("3 != 3"), Ok(0.0));
    assert_eq!(value("1 \u{2264} 2"), Ok(1.0));
    let abs = Expr::parse("x > 0 ? x : -x").unwrap();
    assert_eq!((abs.at(-3.0), abs.at(2.0)), (3.0, 2.0));
    // right to left
    let sign = Expr::parse("x > 0 ? 1 : x < 0 ? -1 : 0").unwrap();
    assert_eq!(
        (sign.at(5.0), sign.at(-5.0), sign.at(0.0)),
        (1.0, -1.0, 0.0)
    );
    let pw = Expr::parse("piecewise(x < 0, -x, x)").unwrap();
    assert_eq!((pw.at(-2.0), pw.at(3.0)), (2.0, 3.0));
    let pw = Expr::parse("piecewise(x < 0, -1, x < 1, 0)").unwrap();
    assert!(pw.at(2.0).is_nan(), "no case holds, no default");
    assert_eq!(Expr::parse("x > 0").unwrap().at(1.0), 1.0);
    assert_eq!(Expr::parse("max(0, sin(x))").unwrap().at(-1.0), 0.0);
}

#[test]
fn errors() {
    assert_eq!(value(""), Err(Error::Empty));
    assert_eq!(value("1/0"), Err(Error::DivisionByZero));
    assert_eq!(value("sqrt(-1)"), Err(Error::Undefined));
    // infinite is a value
    assert_eq!(value("ln(0)"), Ok(f64::NEG_INFINITY));
    assert_eq!(shown("inf"), "\u{221e}");
    assert_eq!(shown("171!"), "\u{221e}");
    assert_eq!(value("foo(2)"), Err(Error::UnknownName("foo".into())));
    assert_eq!(value("1+"), Err(Error::Unexpected(2)));
    assert_eq!(value("(1+2))"), Err(Error::Unexpected(5)));
    assert_eq!(value("sin"), Err(Error::Unexpected(3)));
    assert_eq!(value("("), Err(Error::Unclosed));
    assert_eq!(
        value("clamp(1, 2)"),
        Err(Error::Arity("clamp".into(), "3 arguments: x, low, high"))
    );
    assert_eq!(value("atan2 1"), Err(Error::Unexpected(6)));
    assert_eq!(value("1 + 2 = 3"), Err(Error::Assign));
    // an open bracket at the end closes there
    assert_eq!(value("2*(3+4"), Ok(14.0));
    assert_eq!(value("max(1, 2"), Ok(2.0));
    assert_eq!(value("x+1"), Err(Error::Undefined));
}

#[test]
fn a_plot_has_no_errors_only_gaps() {
    let f = Expr::parse("1/x").unwrap();
    assert!(f.at(0.0).is_infinite());
    assert!(Expr::parse("sqrt(x)").unwrap().at(-1.0).is_nan());
}

#[test]
fn variables() {
    let mut s = Session::default();
    assert_eq!(s.run("a = 2.5"), Ok(Outcome::Variable("a".into(), 2.5)));
    assert_eq!(s.run("2a"), Ok(Outcome::Value(5.0)));
    // the value it has now
    assert_eq!(s.run("a = a + 1"), Ok(Outcome::Variable("a".into(), 3.5)));
    assert_eq!(s.run("A*2"), Ok(Outcome::Value(7.0)), "names have no case");
    assert_eq!(s.run("rate = 2"), Ok(Outcome::Variable("rate".into(), 2.0)));
    assert_eq!(s.run("rate a"), Ok(Outcome::Value(7.0)));
    assert_eq!(s.run("ratea"), Ok(Outcome::Value(7.0)), "run together");
    assert_eq!(s.run("b = x + 1"), Err(Error::VariableOfX("b".into())));
    assert_eq!(s.run("pi = 3"), Err(Error::BuiltIn("pi".into())));
    assert_eq!(s.run("sin = 3"), Err(Error::BuiltIn("sin".into())));
    assert_eq!(s.run("2 = 3"), Err(Error::Assign));
    // a function of x with a variable: a plot
    assert_eq!(s.run("a*sin(x)"), Ok(Outcome::Plot));
    let e = s.parse("a*x").unwrap();
    assert_eq!(e.at(2.0), 7.0);
}

#[test]
fn user_functions() {
    let mut s = Session::default();
    assert_eq!(
        s.run("f(x) = x^2 + 1"),
        Ok(Outcome::Function("f".into(), vec!["x".into()]))
    );
    assert_eq!(s.run("f(3)"), Ok(Outcome::Value(10.0)));
    assert_eq!(s.run("f 2"), Ok(Outcome::Value(5.0)), "one argument, bare");
    assert_eq!(s.run("2f(1)"), Ok(Outcome::Value(4.0)));
    s.run("g(x) = sin(f(x))").unwrap();
    assert_eq!(s.parse("g(x)").unwrap().at(0.0), 1f64.sin());
    s.run("h(a, b) = hypot(a, b)").unwrap();
    assert_eq!(s.run("h(3, 4)"), Ok(Outcome::Value(5.0)));
    assert_eq!(
        s.run("h(3)"),
        Err(Error::Arity("h".into(), "its arguments"))
    );
    // a redefinition reaches what calls it, parsed after
    s.run("f(x) = 2x").unwrap();
    assert_eq!(s.run("g(0.5)"), Ok(Outcome::Value(1f64.sin())));
    // x in a function that doesn't take it
    assert_eq!(s.run("k(t) = t + x"), Err(Error::FreeX("k".into())));
    // a function of t, plotted through x
    s.run("sq(t) = t*t").unwrap();
    assert_eq!(s.parse("sq(x)").unwrap().at(3.0), 9.0);
    // a name is a variable or a function
    s.run("f = 3").unwrap();
    assert_eq!(s.run("f*2"), Ok(Outcome::Value(6.0)));
    // g calls a function f no longer is
    assert_eq!(s.run("g(1)"), Err(Error::Undefined));
}

#[test]
fn recursion_is_refused() {
    let mut s = Session::default();
    assert_eq!(s.run("f(x) = f(x-1)"), Err(Error::Recursive("f".into())));
    s.run("f(x) = x").unwrap();
    s.run("g(x) = f(x) + 1").unwrap();
    assert_eq!(s.run("f(x) = g(x)"), Err(Error::Recursive("f".into())));
    // f is still what it was
    assert_eq!(s.run("g(1)"), Ok(Outcome::Value(2.0)));
}

#[test]
fn a_check_keeps_nothing() {
    let s = Session::default();
    assert_eq!(s.check("a = 2"), Ok(Outcome::Variable("a".into(), 2.0)));
    assert_eq!(s.check("a"), Err(Error::UnknownName("a".into())));
}

#[test]
fn formatting() {
    assert_eq!(shown("0.1+0.2"), "0.3");
    assert_eq!(shown("1234567.5"), "1,234,567.5");
    assert_eq!(shown("1/3"), "0.333333333333");
    assert_eq!(shown("-1000"), "-1,000");
    assert_eq!(shown("2^60"), "1.1529215046e18");
    assert_eq!(shown("10^20"), "1e20");
    assert_eq!(shown("10^-12"), "1e-12");
    assert_eq!(shown("100/4"), "25");
    assert_eq!(format(-0.0), "0");
    assert_eq!(format(-1e-13), "-1e-13");
    assert_eq!(format(f64::NEG_INFINITY), "-\u{221e}");
}
