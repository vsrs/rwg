//! Chapters 1.2, 2.4 and 2.6: an rwg app with no JavaScript - a Rust
//! click listener and a host-registered CSS function, both written in Rust.
//!
//!   cargo run -p rwg-docs-native

use rwg::Value;
use rwg::css::{
    CssEvalContext, CssEvaluator, CssExpectedType, CssFunction, CssFunctionCall, CssFunctionError,
};

/// `app-spacing(n)` in CSS: n steps of 4 DIP - the app's spacing scale.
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
            return Err(CssFunctionError::new("app-spacing() expects one argument"));
        }
        let steps = evaluator.required_arg(call, 0, CssExpectedType::Number, context)?;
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

fn main() {
    // A CSS function every document of the app can use.
    rwg::register_css_function("app-spacing", Spacing).expect("not a built-in name");

    rwg::Window::builder()
        .title("Native rwg - no JavaScript")
        .html(include_str!("page.html"))
        .on_ready(|_window, doc| {
            let button = doc.query("#go").expect("the button");
            let msg = doc.query("#msg").expect("the message");
            let remote = doc.remote();
            let mut n = 0u32;
            doc.on(button, rwg::events::EventKind::Click, move |_ctx, _ev| {
                n += 1;
                remote.post(move |doc| {
                    let times = if n == 1 { "time" } else { "times" };
                    doc.set_text(msg, &format!("Clicked {n} {times} - handled in Rust."));
                });
            });
        })
        .open();

    if let Err(e) = rwg::run() {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg::{Document, Size};

    #[test]
    fn spacing_function_styles_the_page() {
        rwg::register_css_function("app-spacing", Spacing).unwrap();
        let mut doc = Document::new();
        doc.set_viewport(Size::new(400.0, 300.0));
        doc.load_html(
            "<style>:root{--steps:10}#a{width:calc(app-spacing(var(--steps))*2);height:10px;padding:app-spacing(1) max(app-spacing(1),8px)}</style><div id=a></div>",
        );
        let mut measure = rwg::CrudeText;
        doc.pump(&mut measure);
        let a = doc.query("#a").unwrap();
        let rect = doc.box_of(a).unwrap();
        assert_eq!(rect.w, 80.0 + 2.0 * 8.0); // width + horizontal padding
        assert_eq!(rect.h, 10.0 + 2.0 * 4.0); // height + vertical padding
    }
}
