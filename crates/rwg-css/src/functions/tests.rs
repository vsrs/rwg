use super::*;
use crate::tokenizer::tokenize;

#[test]
fn literal_keeps_canonical_value_unit() {
    let expr = parse_expr(&tokenize("2rem")).unwrap();
    assert!(matches!(
        expr,
        CssExpr::Literal(Value::Length(v)) if v == Length::new(2.0, LengthUnit::Rem)
    ));
}

#[test]
fn custom_props_are_lazy_and_cycle_checked() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default().with_custom("--a", CssExpr::Literal(Value::Float(3.0)));
    let mut evaluator = CssEvaluator::new(&registry);
    let value = evaluator
        .evaluate(
            &CssExpr::Var {
                name: "--a".into(),
                fallback: None,
            },
            CssExpectedType::Number,
            &cx,
        )
        .unwrap();
    assert_eq!(value.as_f64(), Some(3.0));
}

#[test]
fn parse_nested_call_and_var_fallback() {
    let expr = parse_expr(&tokenize("min(var(--gap, 4px), 12px)")).unwrap();
    let CssExpr::Call(call) = expr else {
        panic!("call expected")
    };
    assert_eq!(call.name, "min");
    assert_eq!(call.positional.len(), 2);
    assert!(matches!(call.positional[0], CssExpr::Var { .. }));
}

fn eval_number(src: &str) -> f64 {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize(src)).unwrap();
    evaluator
        .evaluate(&expr, CssExpectedType::Number, &cx)
        .unwrap()
        .as_f64()
        .unwrap()
}

#[test]
fn min_max_clamp_evaluate_correctly() {
    assert_eq!(eval_number("min(3, 7)"), 3.0);
    assert_eq!(eval_number("max(3, 7)"), 7.0);
    assert_eq!(
        eval_number("clamp(0, 5, 10)"),
        5.0,
        "inside the range: passes through"
    );
    assert_eq!(
        eval_number("clamp(0, -5, 10)"),
        0.0,
        "below the range: clamps to the min"
    );
    assert_eq!(
        eval_number("clamp(0, 15, 10)"),
        10.0,
        "above the range: clamps to the max"
    );
}

#[test]
fn clamp_with_inverted_bounds_does_not_panic() {
    // CSS defines clamp(MIN, VAL, MAX) as max(MIN, min(VAL, MAX)), which
    // is well-defined even when MIN > MAX (an author mistake, not
    // invalid syntax) -- it must not panic. An earlier version used
    // f64::clamp(val, lo, hi) directly, which panics whenever lo > hi.
    assert_eq!(eval_number("clamp(20, 5, 10)"), 20.0);
}

#[test]
fn registering_the_same_function_name_twice_is_an_error() {
    let mut registry = CssFunctionRegistry::new_standard();
    // "min" is already installed by `new_standard`'s `register_builtins`.
    let err = registry
        .register("min", NumericBuiltin { name: "min" })
        .unwrap_err();
    assert!(err.message.contains("min"));
}

#[test]
fn var_resolves_fallback_when_the_custom_property_is_absent() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let value = evaluator
        .evaluate(
            &CssExpr::Var {
                name: "--missing".into(),
                fallback: Some(Box::new(CssExpr::Literal(Value::Float(9.0)))),
            },
            CssExpectedType::Number,
            &cx,
        )
        .unwrap();
    assert_eq!(value.as_f64(), Some(9.0));
}

#[test]
fn var_with_no_fallback_and_no_value_is_an_error() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let err = evaluator
        .evaluate(
            &CssExpr::Var {
                name: "--missing".into(),
                fallback: None,
            },
            CssExpectedType::Any,
            &cx,
        )
        .unwrap_err();
    assert!(err.message.contains("--missing"));
}

#[test]
fn self_referential_custom_property_is_a_cycle_error_not_infinite_recursion() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default().with_custom(
        "--a",
        CssExpr::Var {
            name: "--a".into(),
            fallback: None,
        },
    );
    let mut evaluator = CssEvaluator::new(&registry);
    let err = evaluator
        .evaluate(
            &CssExpr::Var {
                name: "--a".into(),
                fallback: None,
            },
            CssExpectedType::Any,
            &cx,
        )
        .unwrap_err();
    assert!(err.message.contains("cyclic"));
}

#[test]
fn calling_an_unregistered_function_is_an_error() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize("nope(1)")).unwrap();
    let err = evaluator
        .evaluate(&expr, CssExpectedType::Any, &cx)
        .unwrap_err();
    assert!(err.message.contains("nope"));
}

#[test]
fn validate_expected_rejects_a_type_mismatch_for_every_expected_kind() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    // a bare number literal satisfies none of these expectations.
    for expected in [
        CssExpectedType::Length,
        CssExpectedType::Percentage,
        CssExpectedType::Color,
        CssExpectedType::String,
    ] {
        let err = evaluator
            .evaluate(&CssExpr::Literal(Value::Float(1.0)), expected, &cx)
            .unwrap_err();
        assert!(err.message.contains("expected"));
    }
    // `Any` accepts it.
    assert!(
        evaluator
            .evaluate(
                &CssExpr::Literal(Value::Float(1.0)),
                CssExpectedType::Any,
                &cx
            )
            .is_ok()
    );
}

#[test]
fn numeric_builtin_requires_at_least_one_argument() {
    let err = eval_err("min()");
    assert!(err.contains("requires arguments"));
}

#[test]
fn clamp_requires_exactly_three_arguments() {
    assert!(eval_err("clamp(1, 2)").contains("exactly 3"));
    assert!(eval_err("clamp(1, 2, 3, 4)").contains("exactly 3"));
}

#[test]
fn min_max_reject_mismatched_argument_types() {
    // a number and a length are different `Value` variants.
    assert!(eval_err("min(3, 10px)").contains("identical types"));
}

#[test]
fn min_max_clamp_work_on_lengths_not_just_bare_numbers() {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize("clamp(4px, 100px, 12px)")).unwrap();
    let value = evaluator
        .evaluate(&expr, CssExpectedType::Length, &cx)
        .unwrap();
    assert!(matches!(value, Value::Length(v) if v == Length::dip(12.0)));
}

fn eval_err(src: &str) -> String {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize(src)).unwrap();
    evaluator
        .evaluate(&expr, CssExpectedType::Any, &cx)
        .unwrap_err()
        .message
}

#[test]
fn parse_expr_rejects_an_unterminated_function_call() {
    let err = parse_expr(&tokenize("min(1, 2")).unwrap_err();
    assert!(err.message.contains("unterminated"));
}

#[test]
fn parse_expr_rejects_zero_or_many_component_values() {
    assert!(parse_expr(&[]).is_err());
    let tokens = tokenize("1 2");
    assert!(parse_expr(&tokens).is_err());
}

#[test]
fn parse_expr_rejects_an_unsupported_component_value() {
    // a bare string token isn't one of the component-value kinds
    // `parse_expr` knows how to turn into a `CssExpr`.
    let err = parse_expr(&tokenize("\"x\"")).unwrap_err();
    assert!(err.message.contains("unsupported"));
}

#[test]
fn var_requires_a_name_argument() {
    let err = parse_expr(&tokenize("var()")).unwrap_err();
    assert!(err.message.contains("custom property name"));
}

#[test]
fn var_name_must_be_an_identifier() {
    let err = parse_expr(&tokenize("var(1px)")).unwrap_err();
    assert!(err.message.contains("custom property name"));
}

#[test]
fn var_name_must_start_with_double_dash() {
    let err = parse_expr(&tokenize("var(color)")).unwrap_err();
    assert!(err.message.contains("must start with"));
}

#[test]
fn var_accepts_at_most_two_arguments() {
    let err = parse_expr(&tokenize("var(--a, 1px, 2px)")).unwrap_err();
    assert!(err.message.contains("at most two"));
}

#[test]
fn split_arguments_rejects_unbalanced_parens() {
    assert!(parse_expr(&tokenize("min(1, 2))")).is_err());
}

#[test]
fn named_arguments_parse_alongside_positional_ones() {
    let expr = parse_expr(&tokenize("host-fn(1px, angle: 45)")).unwrap();
    let CssExpr::Call(call) = expr else {
        panic!("call expected")
    };
    assert_eq!(call.positional.len(), 1);
    assert_eq!(call.named.len(), 1);
    assert_eq!(call.named[0].0, "angle");
    assert!(matches!(call.named[0].1, CssExpr::Literal(Value::Float(v)) if v == 45.0));
}

#[test]
fn parse_dimension_rejects_an_unknown_unit() {
    let err = parse_expr(&tokenize("3furlongs")).unwrap_err();
    assert!(err.message.contains("unknown CSS unit"));
}

#[test]
fn parse_dimension_covers_every_recognized_unit() {
    let units = [
        ("1px", LengthUnit::Dip),
        ("1dip", LengthUnit::Dip),
        ("1em", LengthUnit::Em),
        ("1ex", LengthUnit::Ex),
        ("1ch", LengthUnit::Ch),
        ("1vw", LengthUnit::Vw),
        ("1vh", LengthUnit::Vh),
        ("1vmin", LengthUnit::Vmin),
        ("1vmax", LengthUnit::Vmax),
        ("1pt", LengthUnit::Pt),
        ("1pc", LengthUnit::Pc),
        ("1in", LengthUnit::In),
        ("1cm", LengthUnit::Cm),
        ("1mm", LengthUnit::Mm),
    ];
    for (src, unit) in units {
        let expr = parse_expr(&tokenize(src)).unwrap();
        assert!(
            matches!(expr, CssExpr::Literal(Value::Length(v)) if v == Length::new(1.0, unit)),
            "{src} should parse as {unit:?}"
        );
    }
}

// --- ADR-0055: colour functions ----------------------------------------

/// ADR-0138: `/` and `*` split a list spaced or not, `+` / `-` when
/// spaced; angles parse; a delimiter is no value of its own.
#[test]
fn delimiters_and_angles_parse_into_lists() {
    let CssExpr::Call(call) =
        parse_expr(&tokenize("f(20/50% * 2, 1turn, calc(1px + 2px))")).unwrap()
    else {
        panic!("a call");
    };
    let CssExpr::List(items) = &call.positional[0] else {
        panic!("a list: {:?}", call.positional[0]);
    };
    assert!(matches!(
        items.as_slice(),
        [
            CssExpr::Literal(Value::Float(_)),
            CssExpr::Delim('/'),
            CssExpr::Literal(Value::Length(Length {
                unit: LengthUnit::Percent,
                ..
            })),
            CssExpr::Delim('*'),
            CssExpr::Literal(Value::Float(_)),
        ]
    ));
    assert!(matches!(
        call.positional[1],
        CssExpr::Literal(Value::Angle(v)) if v == Angle::new(1.0, AngleUnit::Turn)
    ));
    let CssExpr::Call(calc) = &call.positional[2] else {
        panic!("calc");
    };
    assert!(matches!(
        calc.positional[0],
        CssExpr::List(ref l) if matches!(l[1], CssExpr::Delim('+'))
    ));

    let registry = CssFunctionRegistry::new_standard();
    let err = CssEvaluator::new(&registry)
        .evaluate(
            &CssExpr::Delim('/'),
            CssExpectedType::Any,
            &CssEvalContext::default(),
        )
        .unwrap_err();
    assert!(err.message.contains("`/`"), "{}", err.message);
}

/// ADR-0138: a nested call's source is the parsed call written back,
/// `var()` from the context; a function that doesn't parse its own
/// source never has it built.
#[test]
fn nested_colour_source_is_written_back() {
    struct Probe(Rc<std::cell::RefCell<Option<String>>>);
    impl CssFunction for Probe {
        fn evaluate_color_source(
            &self,
            source: &CssColorSource<'_>,
        ) -> Option<Result<Color, CssFunctionError>> {
            *self.0.borrow_mut() = Some(source.text().to_string());
            Some(Ok(Color::rgb(1, 2, 3)))
        }
        fn evaluate(
            &self,
            _: &CssFunctionCall,
            _: &mut CssEvaluator<'_>,
            _: CssExpectedType,
            _: &CssEvalContext,
        ) -> Result<Value, CssFunctionError> {
            Err(CssFunctionError::new("not used"))
        }
    }
    let seen = Rc::new(std::cell::RefCell::new(None));
    let mut registry = CssFunctionRegistry::new_standard();
    registry.register("probe", Probe(seen.clone())).unwrap();
    let cx = CssEvalContext::default()
        .with_custom("--a", CssExpr::Literal(Value::Length(Length::dip(0.5))));
    let expr = parse_expr(&tokenize(
        "color-mix(in srgb, PROBE(60% var(--a) 3deg/var(--b, 1), #ff000080), red)",
    ))
    .unwrap();
    let mixed = CssEvaluator::new(&registry)
        .evaluate(&expr, CssExpectedType::Color, &cx)
        .unwrap();
    assert_eq!(
        seen.borrow().as_deref(),
        Some("60% 0.5px 3deg / 1, #ff000080")
    );
    assert_eq!(
        mixed,
        Value::Color(Color::rgb(1, 2, 3).lerp(Color::rgb(255, 0, 0), 0.5))
    );
    // where no colour is expected, the source parser isn't asked
    *seen.borrow_mut() = None;
    let call = parse_expr(&tokenize("probe(1)")).unwrap();
    let _ = CssEvaluator::new(&registry).evaluate(&call, CssExpectedType::Length, &cx);
    assert_eq!(*seen.borrow(), None);
}

fn eval_color(src: &str) -> Color {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize(src)).unwrap();
    match evaluator
        .evaluate(&expr, CssExpectedType::Color, &cx)
        .unwrap()
    {
        Value::Color(c) => c,
        other => panic!("{src} did not evaluate to a colour: {other:?}"),
    }
}

fn eval_color_err(src: &str) -> String {
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize(src)).unwrap();
    evaluator
        .evaluate(&expr, CssExpectedType::Color, &cx)
        .unwrap_err()
        .message
}

#[test]
fn registry_rgb_hsl_hsv_match_the_hand_rolled_parser() {
    assert_eq!(eval_color("rgb(255, 0, 0)"), Color::rgb(255, 0, 0));
    assert_eq!(eval_color("rgba(0, 0, 0, 0.5)"), Color::rgba(0, 0, 0, 128));
    assert_eq!(eval_color("rgb(100%, 0%, 50%)"), Color::rgb(255, 0, 128));
    assert_eq!(eval_color("hsl(0, 100%, 50%)"), Color::rgb(255, 0, 0));
    let green = eval_color("hsla(120, 100%, 25%, 1)");
    assert!(green.g > green.r && green.g > green.b, "{green:?}");
    assert_eq!(eval_color("hsv(0, 50%, 100%)"), Color::rgb(255, 128, 128));
    assert_eq!(
        eval_color("hsva(240, 100%, 100%, 50%)"),
        Color::rgba(0, 0, 255, 128)
    );
}

#[test]
fn registry_rgb_wrong_argument_count_is_an_error() {
    assert!(eval_color_err("rgb(1, 2)").contains("requires 3"));
    assert!(eval_color_err("rgba(1, 2, 3)").contains("requires 4"));
}

#[test]
fn hex_and_named_colour_literals_evaluate_directly() {
    assert_eq!(eval_color("#ff0000"), Color::rgb(255, 0, 0));
    assert_eq!(eval_color("#f00"), Color::rgb(255, 0, 0));
    assert_eq!(eval_color("red"), Color::rgb(255, 0, 0));
    assert_eq!(eval_color("rebeccapurple"), Color::rgb(0x66, 0x33, 0x99));
}

#[test]
fn an_ident_stays_a_plain_string_when_a_colour_is_not_expected() {
    // "red" is only resolved as a named colour when a Color is actually
    // expected -- elsewhere (e.g. a host function's own keyword
    // vocabulary) it must stay an opaque string.
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let expr = parse_expr(&tokenize("red")).unwrap();
    let value = evaluator
        .evaluate(&expr, CssExpectedType::Any, &cx)
        .unwrap();
    assert!(matches!(value, Value::String(s) if &*s == "red"));
}

#[test]
fn currentcolor_inside_a_nested_function_is_a_clear_error() {
    let err = eval_color_err("color-mix(in srgb, currentcolor, blue)");
    assert!(err.contains("currentcolor"), "{err}");
}

#[test]
fn a_space_separated_list_cannot_be_evaluated_generically() {
    // `CssExpr::List` (e.g. `red 40%`) only has meaning to a function
    // that destructures its own arguments directly (color-mix); asking
    // the generic evaluator for its value is always an error.
    let registry = CssFunctionRegistry::new_standard();
    let cx = CssEvalContext::default();
    let mut evaluator = CssEvaluator::new(&registry);
    let list = CssExpr::List(vec![
        CssExpr::Literal(Value::Float(1.0)),
        CssExpr::Literal(Value::Float(2.0)),
    ]);
    let err = evaluator
        .evaluate(&list, CssExpectedType::Any, &cx)
        .unwrap_err();
    assert!(err.message.contains("list"));
}

#[test]
fn color_mix_even_split_with_no_percentages() {
    assert_eq!(
        eval_color("color-mix(in srgb, red, blue)"),
        Color::rgb(255, 0, 0).lerp(Color::rgb(0, 0, 255), 0.5)
    );
}

#[test]
fn color_mix_respects_explicit_percentages() {
    // 40% red, 60% blue -- already sums to 100%, no renormalization.
    assert_eq!(
        eval_color("color-mix(in srgb, red 40%, blue 60%)"),
        Color::rgb(255, 0, 0).lerp(Color::rgb(0, 0, 255), 0.6)
    );
}

#[test]
fn color_mix_one_percentage_implies_the_other() {
    assert_eq!(
        eval_color("color-mix(in srgb, red 30%, blue)"),
        eval_color("color-mix(in srgb, red 30%, blue 70%)"),
    );
}

#[test]
fn color_mix_percentages_over_100_are_renormalized() {
    // 80% + 80% = 160% -- normalizes to the same 50/50 as no percentages
    // at all (equal weights either way), full alpha (sum >= 100%).
    let mixed = eval_color("color-mix(in srgb, red 80%, blue 80%)");
    assert_eq!(mixed, eval_color("color-mix(in srgb, red, blue)"));
    assert_eq!(mixed.a, 255);
}

#[test]
fn color_mix_percentages_under_100_reduce_the_result_alpha() {
    // 20% + 20% = 40% -- normalizes to a 50/50 rgb mix (same hue as
    // above) but the result is only 40% as opaque.
    let mixed = eval_color("color-mix(in srgb, red 20%, blue 20%)");
    let full = eval_color("color-mix(in srgb, red, blue)");
    assert_eq!((mixed.r, mixed.g, mixed.b), (full.r, full.g, full.b));
    assert_eq!(mixed.a, (255.0f32 * 0.4).round() as u8);
}

#[test]
fn color_mix_with_transparent_fades_the_colour() {
    // premultiplied: 15% of a green and 85% of nothing is that green at
    // 15% opacity, not a dark grey (CSS Color 5)
    let mixed = eval_color("color-mix(in srgb, #2f7d55 15%, transparent)");
    assert_eq!((mixed.r, mixed.g, mixed.b), (0x2f, 0x7d, 0x55));
    assert_eq!(mixed.a, (255.0f32 * 0.15).round() as u8);
}

#[test]
fn color_mix_weighs_each_colour_by_its_alpha() {
    // half-transparent red and opaque blue, 50/50: blue weighs twice as
    // much in the colour, the alpha is the plain average
    let mixed = eval_color("color-mix(in srgb, rgba(255, 0, 0, 0.5), blue)");
    // the red's alpha is stored as 128 / 255
    assert_eq!(
        mixed.a,
        ((128.0f32 / 255.0 + 1.0) / 2.0 * 255.0).round() as u8
    );
    assert_eq!((mixed.r, mixed.g, mixed.b), (85, 0, 170));
}

#[test]
fn color_mix_supports_nested_functions_and_hex() {
    assert_eq!(
        eval_color("color-mix(in srgb, rgb(255, 0, 0), #0000ff)"),
        Color::rgb(255, 0, 0).lerp(Color::rgb(0, 0, 255), 0.5)
    );
}

#[test]
fn color_mix_rejects_an_unsupported_colour_space() {
    let err = eval_color_err("color-mix(in oklch, red, blue)");
    assert!(err.contains("oklch"), "{err}");
}

#[test]
fn color_mix_requires_the_in_keyword() {
    let err = eval_color_err("color-mix(srgb, red, blue)");
    assert!(err.contains("`in <color-space>`"), "{err}");
}

#[test]
fn color_mix_rejects_out_of_range_percentages() {
    assert!(eval_color_err("color-mix(in srgb, red 150%, blue)").contains("0% and 100%"));
    assert!(eval_color_err("color-mix(in srgb, red -10%, blue)").contains("0% and 100%"));
}

#[test]
fn color_mix_rejects_two_zero_percentages() {
    let err = eval_color_err("color-mix(in srgb, red 0%, blue 0%)");
    assert!(err.contains("not both be zero"), "{err}");
}

#[test]
fn color_mix_requires_exactly_three_arguments() {
    assert!(eval_color_err("color-mix(in srgb, red)").contains("requires"));
    assert!(eval_color_err("color-mix(in srgb, red, blue, green)").contains("requires"));
}

#[test]
fn a_css_function_error_is_a_std_error() {
    let e: Box<dyn std::error::Error> = CssFunctionError::new("brand() takes no arguments").into();
    assert_eq!(e.to_string(), "brand() takes no arguments");
}

/// The colour and numeric functions' other mistakes: `hsl` / `hsv` with
/// the wrong count or a hue that isn't a number, `color-mix` with its
/// space misspelt, lengths in two units.
#[test]
fn function_argument_mistakes() {
    assert!(eval_color_err("hsl(0, 100%)").contains("requires 3"));
    assert!(eval_color_err("hsla(0, 100%, 50%)").contains("requires 4"));
    assert!(eval_color_err("hsv(0, 100%)").contains("requires 3"));
    assert!(eval_color_err("hsva(0, 100%, 50%)").contains("requires 4"));
    assert!(eval_color_err("hsl(red, 100%, 50%)").contains("hue"));
    assert!(eval_color_err("hsv(10%, 100%, 50%)").contains("hue"));
    assert!(eval_color_err("color-mix(on srgb, red, blue)").contains("`in`"));
    assert!(eval_color_err("color-mix(in, red, blue)").contains("in <color-space>"));
    assert!(eval_err("max(10px, 2em)").contains("one unit"));
    // a whole-number hue
    assert_eq!(eval_color("hsl(120, 100%, 50%)"), Color::rgb(0, 255, 0));
    assert_eq!(eval_color("hsv(0, 100%, 100%)"), Color::rgb(255, 0, 0));
}

/// A call written back as text: its named arguments after the
/// positional ones, a nested call, a `var()` that resolves and one that
/// doesn't.
#[test]
fn a_call_written_back_as_text() {
    let cx = CssEvalContext::default().with_custom("--a", CssExpr::Literal(Value::Float(3.0)));
    let expr = parse_expr(&tokenize("f(1 x, min(2, var(--a)), var(--nope), k: 4)")).unwrap();
    let CssExpr::Call(call) = expr else {
        panic!("a call")
    };
    let mut out = String::new();
    write_arguments(&call, &cx, 0, &mut out);
    assert_eq!(out, "1 x, min(2, 3), var(--nope), k: 4");
}
