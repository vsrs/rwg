use rwg::Value;

fn install_math() {
    rwg::expose("app.calculate", |_, args| {
        let [op, a, b] = args else {
            return Err("Expected an operation and two numbers".into());
        };
        let a = a.as_f64().ok_or("Missing left operand")?;
        let b = b.as_f64().ok_or("Missing right operand")?;
        let result = match op.as_str().unwrap_or_default() {
            "+" => a + b,
            "-" => a - b,
            "*" => a * b,
            "/" => a / b,
            "^" => a.powf(b),
            "abs" => a.abs(),
            "sin" => a.sin(),
            "cos" => a.cos(),
            "tan" => a.tan(),
            "ln" => a.ln(),
            "log10" => a.log10(),
            _ => return Err("Unknown operation".into()),
        };
        Ok(if result.is_finite() {
            Value::from(result)
        } else {
            Value::Null
        })
    })
    .unwrap();
}

fn page(step: u8) -> String {
    let mut css = String::new();
    let mut js = String::new();
    if step >= 2 {
        css.push_str(include_str!("calculator/layout.css"));
    }
    if step >= 3 {
        js.push_str(if step >= 6 {
            install_math();
            include_str!("calculator/bridge.js")
        } else {
            include_str!("calculator/arithmetic.js")
        });
        js.push_str(include_str!("calculator/input.js"));
    }
    if step >= 4 {
        js.push_str(include_str!("calculator/keyboard.js"));
    }
    if step >= 5 {
        js.push_str(include_str!("calculator/science.js"));
    }
    if step >= 7 {
        css.push_str(include_str!("calculator/theme.css"));
    }
    let body = include_str!("calculator/page.html");
    format!("<style>{css}</style>{body}<script>{js}</script>")
}

fn main() {
    let step = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "7".into())
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=7).contains(n))
        .expect("Choose a lesson from 1 to 7");
    rwg::run_window("Calculator", &page(step)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg::events::{Code, EventKind, Modifiers, NamedKey};
    use rwg::{Document, Size};

    fn load(step: u8) -> Document {
        let mut doc = Document::new();
        doc.set_viewport(Size::new(336.0, 480.0));
        doc.load_html(&page(step));
        doc.pump(&mut rwg::CrudeText);
        assert!(doc.component_failures().is_empty());
        doc
    }

    fn text(doc: &Document, id: &str) -> String {
        doc.dom().text_content(doc.query(id).unwrap())
    }

    fn click(doc: &mut Document, label: &str) {
        let node = doc
            .query_all("button")
            .into_iter()
            .find(|&node| doc.dom().text_content(node) == label)
            .unwrap_or_else(|| panic!("Missing button {label}"));
        doc.dispatch_dom_event(node, EventKind::Click);
        doc.pump(&mut rwg::CrudeText);
    }

    #[test]
    fn lessons_build_on_the_same_keypad() {
        for step in 1..=7 {
            let mut doc = load(step);
            assert_eq!(text(&doc, "#display"), "0");
            if step >= 2 {
                let clear = doc.box_of(doc.query("#clear").unwrap()).unwrap();
                assert!(
                    (clear.w - 300.0).abs() < 1.0,
                    "step {step}: {clear:?}"
                );
            }
            for key in ["7", "+", "5", "="] {
                click(&mut doc, key);
            }
            assert_eq!(
                text(&doc, "#display"),
                if step < 3 { "0" } else { "12" }
            );
            if step >= 6 {
                assert_eq!(text(&doc, "#last"), "7 + 5");
            }
        }
    }

    #[test]
    fn keyboard_and_buttons_share_input() {
        let mut doc = load(4);
        doc.key_down('2', Code::Digit2, Modifiers::default(), false);
        click(&mut doc, "*");
        click(&mut doc, "3");
        doc.key_down(NamedKey::Enter, Code::Enter, Modifiers::default(), false);
        assert_eq!(text(&doc, "#display"), "6");
        doc.key_down(
            NamedKey::Escape,
            Code::Escape,
            Modifiers::default(),
            false,
        );
        assert_eq!(text(&doc, "#display"), "0");
    }

    #[test]
    fn script_and_rust_agree() {
        for step in 5..=7 {
            let mut doc = load(step);
            for (keys, expected) in [
                ("2 ^ 3 =", "8"),
                ("0 - 4 = abs", "4"),
                ("0 cos", "1"),
                ("0 sin", "0"),
                ("0 tan", "0"),
                ("1 ln", "0"),
                ("1 0 0 log10", "2"),
                ("0 . 1 + 0 . 2 =", "0.3"),
                ("2 + 0 cos =", "3"),
                ("1 / 0 =", "Error"),
                ("0 ln", "Error"),
                ("0 ln 4", "4"),
            ] {
                click(&mut doc, "C");
                for key in keys.split_whitespace() {
                    click(&mut doc, key);
                }
                assert_eq!(
                    text(&doc, "#display"),
                    expected,
                    "step {step}, {keys}"
                );
            }
        }
    }
}
