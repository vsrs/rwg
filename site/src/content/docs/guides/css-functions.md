---
title: Native CSS functions
description: Understand rwg's native CSS value pipeline and extend it with typed Rust functions for application-specific lengths, colors and sizes.
---

CSS functions in rwg are evaluated natively and return typed values rather than strings. The built-in functions and functions registered by the host therefore compose in the same property value:

```css
.card {
  width: calc(100% - app-spacing(4));
  padding: max(app-spacing(2), 8px);
  color: color-mix(in srgb, app-brand(), white 20%);
}
```

There are two implementation paths inside that pipeline. `min()`, `max()`, `clamp()` and nested color functions participate in the native function registry. `calc()` and mixed-unit math use a context-aware evaluator because their result may depend on the element's font, viewport or containing block. A registered function can be used from either path when its typed result fits.

Registration is a Rust API. There is no JavaScript callback API or CSS `@function` rule.

## Register a function

This function turns a unitless step count into the application's 4 DIP spacing unit:

```rust
use rwg::Value;
use rwg::css::{
    CssEvalContext, CssEvaluator, CssExpectedType, CssFunction,
    CssFunctionCall, CssFunctionError,
};

struct Spacing;

impl CssFunction for Spacing {
    fn evaluate(
        &self,
        call: &CssFunctionCall,
        evaluator: &mut CssEvaluator<'_>,
        _expected: CssExpectedType,
        context: &CssEvalContext,
    ) -> Result<Value, CssFunctionError> {
        if call.positional.len() != 1 || !call.named.is_empty() {
            return Err(CssFunctionError::new(
                "app-spacing() expects one argument",
            ));
        }

        let steps = evaluator.required_arg(
            call,
            0,
            CssExpectedType::Number,
            context,
        )?;
        let steps = steps
            .as_f64()
            .ok_or_else(|| CssFunctionError::new("expected a number"))?;

        if !steps.is_finite() || steps < 0.0 {
            return Err(CssFunctionError::new(
                "spacing must be a non-negative finite number",
            ));
        }
        Ok(Value::dip((steps * 4.0) as f32))
    }
}
```

Register it before or after creating documents:

```rust
rwg::register_css_function("app-spacing", Spacing)
    .expect("a unique CSS function name");
```

It now works in stylesheets and inline styles:

```css
:root { --density: 2; }

.toolbar {
  gap: app-spacing(var(--density));
  padding: app-spacing(1) max(app-spacing(2), 12px);
}
```

`required_arg()` evaluates the argument with the requested type. Asking for `Number` rejects a length such as `2px` before `as_f64()` is used. Return a typed `Value`: `Value::dip(...)` for a length, `Value::Color(...)` for a color, or a numeric `Value` for a number.

The runnable `site/examples/native` application contains this function and a headless layout test. From the repository root:

```sh
cargo test --manifest-path site/examples/Cargo.toml -p rwg-docs-native
```

## Choose the registration scope

| API | Scope and timing |
| --- | --- |
| `rwg::register_css_function` | Every document on the UI thread. It may be called late; live documents restyle. |
| `Window::builder().css_function` | The new window's document, registered before its page loads. |
| `Document::register_css_function` | One document. It restyles that document and survives `load_html()` and stylesheet rebuilds. |

A document-local function wins over a host function with the same name. Names are case-insensitive. A duplicate in the same registry, or an attempt to replace a built-in function, is an error. Prefer an application prefix such as `app-`.

## Evaluation rules

- Arguments are parsed CSS expressions. Commas separate positional arguments; `name: value` is an rwg extension available in `call.named`.
- `CssEvaluator` evaluates nested functions and variables using the type requested by the function. Custom properties are substituted before the property is computed.
- A function runs synchronously on the UI thread during style computation. Keep it quick, deterministic and free of blocking work or document mutations.
- A function receives no element or live layout object. Context-dependent units are resolved by the surrounding CSS pipeline, not by application code inspecting the DOM.
- Returning `Err` invalidates the declaration and emits a `css.functions` diagnostic; it does not crash the document.
- A function may capture `Rc` state. Changing that state does not itself invalidate existing computed styles; make a related DOM/style change or otherwise request the required restyle.
- In `width`, `height`, their min/max variants and `size`, a function may return the strings `auto`, `min-content`, `max-content` or `fit-content`. `size` also accepts a two-value array for its two axes.
- A registered color function is not evaluated inside the `background` shorthand. Use `background-color`.

## Functions with custom color syntax

Ordinary comma-separated arguments should use `evaluate()`. A color function that owns whitespace- or slash-separated syntax can additionally implement `evaluate_color_source()`:

```rust
fn evaluate_color_source(
    &self,
    source: &CssColorSource<'_>,
) -> Option<Result<Color, CssFunctionError>> {
    Some(parse_app_color(source.text()))
}
```

`source.text()` contains the arguments after `var()` substitution, without the function name and parentheses. The hook is also used when the color function is nested inside another function such as `color-mix()`. Returning `None` falls back to `evaluate()`.

This hook provides syntax, not a new engine color space: the result is still rwg's `Color` value. Parsing a full standards-defined color function also requires its conversion, interpolation and gamut behavior, so application functions should use their own prefixed names unless they intentionally implement that complete contract.

See [Values and units](/css/values/#native-css-functions) for the exact supported value contexts and [The Rust bridge](/concepts/rust-bridge/#the-bridge-speaks-css-too) for how CSS functions fit with the other Rust integration channels.
