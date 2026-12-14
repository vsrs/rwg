//! Chapter 2.7: exposing Rust functions and native element APIs to scripts.
//!
//!   cargo run -p rwg-docs-bridge

use rwg::dom::NodeId;
use rwg::{Behavior, BehaviorCtx, ScriptProperty, Value};

#[derive(Default)]
struct Counter {
    value: i32,
}

impl Behavior for Counter {
    fn script_methods(&self) -> &'static [&'static str] {
        &["reset"]
    }

    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPERTIES: &[ScriptProperty] = &[ScriptProperty::read_write("value")];
        PROPERTIES
    }

    fn invoke(
        &mut self,
        _: NodeId,
        method: &str,
        args: &[Value],
        _: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        match (method, args) {
            ("reset", []) => {
                self.value = 0;
                Some(Ok(Value::Undefined))
            }
            ("reset", _) => Some(Err("reset() takes no arguments".into())),
            _ => None,
        }
    }

    fn get_property(&mut self, _: NodeId, name: &str, _: &mut BehaviorCtx<'_>) -> Option<Value> {
        (name == "value").then_some(Value::Int(self.value))
    }

    fn set_property(
        &mut self,
        _: NodeId,
        name: &str,
        value: &Value,
        _: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        if name != "value" {
            return None;
        }
        let Some(value) = value.as_i64().and_then(|n| i32::try_from(n).ok()) else {
            return Some(Err("value must be an integer".into()));
        };
        self.value = value;
        Some(Ok(()))
    }
}

fn main() {
    rwg::expose("app.greet", |_call, args| {
        let name = args.first().and_then(|v| v.as_str()).unwrap_or("world");
        Ok(rwg::Value::from(format!("Hello, {name}, from Rust.")))
    })
    .expect("a valid dotted path");

    rwg::attach_behavior("native-counter", |_| Counter::default()).expect("a valid selector");

    if let Err(e) = rwg::run_window("The Rust bridge", include_str!("page.html")) {
        eprintln!("error: {e:?}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behavior_extends_the_element_api() {
        let mut doc = rwg::Document::new();
        doc.attach_behavior("native-counter", |_| Counter::default())
            .unwrap();
        doc.load_html("<native-counter id='counter'></native-counter>");
        doc.pump(&mut rwg::CrudeText);

        assert_eq!(
            doc.eval_script(
                "const c = document.querySelector('#counter'); \
                 c.value = 7; [c.value, typeof c.reset]"
            )
            .unwrap(),
            "[7,\"function\"]"
        );
        assert_eq!(doc.eval_script("c.reset(); c.value").unwrap(), "0");
    }
}
