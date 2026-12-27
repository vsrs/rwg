#![cfg(feature = "native-modules")]

#[rwg::es_module(name = "native_test", warn_skipped_generics = false)]
mod native_test {
    use std::collections::HashMap;

    #[derive(rwg::FromJs, rwg::IntoJs)]
    pub(crate) struct Payload {
        name: String,
        count: i32,
    }

    pub fn add(a: i32, b: i32) -> i32 {
        a + b
    }

    #[allow(dead_code)]
    #[rwg(skip)]
    pub fn hidden() -> i32 {
        99
    }

    #[allow(dead_code)]
    pub fn ignored<T>(value: T) -> T {
        value
    }

    pub struct Counter {
        pub value: i32,
    }

    impl Counter {
        pub fn new(value: i32) -> Self {
            Self { value }
        }

        pub fn increment(&mut self, amount: i32) -> i32 {
            self.value += amount;
            self.value
        }

        pub fn zero() -> i32 {
            0
        }

        pub fn add(&mut self, other: &Counter) {
            self.value += other.value;
        }

        pub fn label(&self, prefix: &str) -> String {
            format!("{prefix}{}", self.value)
        }

        #[allow(dead_code)]
        #[rwg(skip)]
        pub fn hidden(&self) -> i32 {
            99
        }
    }

    pub mod math {
        pub fn double(value: i32) -> i32 {
            value * 2
        }
    }

    pub fn echo_length(value: rwg::Length) -> rwg::Length {
        value
    }

    pub fn echo_duration(value: rwg::Duration) -> rwg::Duration {
        value
    }

    pub fn echo_angle(value: rwg::Angle) -> rwg::Angle {
        value
    }

    pub fn echo_color(value: rwg::Color) -> rwg::Color {
        value
    }

    pub fn echo_date(value: rwg::DateTime) -> rwg::DateTime {
        value
    }

    pub fn move_point(mut value: rwg::Point, dx: f32) -> rwg::Point {
        value.x += dx;
        value
    }

    pub fn byte_count(value: rwg::Bytes) -> usize {
        value.len()
    }

    pub fn sum(values: Vec<i32>) -> i32 {
        values.into_iter().sum()
    }

    pub fn optional(value: Option<i32>) -> Option<i32> {
        value
    }

    pub fn map_total(values: HashMap<String, i32>) -> i32 {
        values.into_values().sum()
    }

    pub fn echo_value(value: rwg::Value) -> rwg::Value {
        value
    }

    pub fn increment_payload(mut value: Payload) -> Payload {
        value.count += 1;
        value
    }

    pub fn checked(value: i32) -> Result<i32, String> {
        (value >= 0)
            .then_some(value)
            .ok_or_else(|| "value must not be negative".to_owned())
    }
}

#[rwg::es_module]
mod default_app {
    pub fn answer() -> i32 {
        42
    }
}

#[test]
fn context_follows_the_document_across_windows_and_reload() {
    use std::{cell::Cell, rc::Rc};
    let a = Rc::new(Cell::new(1_i32));
    let b = Rc::new(Cell::new(10_i32));
    let first = rwg::Window::builder()
        .state(a.clone())
        .html(CONTEXT_PAGE)
        .open();
    let second = rwg::Window::builder()
        .state(b.clone())
        .html(CONTEXT_PAGE)
        .open();
    let eval = |window: rwg::Window| {
        window.with_document(|doc| {
        doc.pump(&mut rwg::CrudeText);
        doc.eval_script("[api.has_window(), api.add(2, 3), api.math.current(), new api.Reader().get(1)]").unwrap()
    }).unwrap()
    };
    assert_eq!(eval(first), "[true,6,6,7]");
    assert_eq!(eval(second), "[true,15,15,16]");
    first
        .with_document(|doc| doc.load_html(CONTEXT_PAGE))
        .unwrap();
    assert_eq!(eval(first), "[true,11,11,12]");
    assert_eq!((a.get(), b.get()), (11, 15));
    first.close();
    second.close();
    assert_eq!(Rc::strong_count(&a), 1);
    assert_eq!(Rc::strong_count(&b), 1);
}

const CONTEXT_PAGE: &str = r#"<script type=module>
    import * as api from "@app/context_test";
    globalThis.api=api;
</script>"#;

#[rwg::es_module]
mod context_test {
    use std::cell::Cell;
    type Caller = rwg::Call;

    pub fn has_window(#[rwg(context)] call: &Caller) -> bool {
        call.window().is_some()
    }

    pub fn add(a: i32, #[rwg(context)] call: &Caller, b: i32) -> Result<i32, String> {
        let value = call.state::<Cell<i32>>()?;
        value.set(value.get() + a + b);
        Ok(value.get())
    }

    pub mod math {
        pub fn current(#[rwg(context)] call: &rwg::Call) -> Result<i32, String> {
            Ok(call.state::<std::cell::Cell<i32>>()?.get())
        }
    }

    pub struct Reader;

    impl Reader {
        pub fn new(#[rwg(context)] _call: &Caller) -> Self {
            Self
        }

        pub fn get(&self, n: i32, #[rwg(context)] call: &Caller) -> Result<i32, String> {
            Ok(call.state::<Cell<i32>>()?.get() + n)
        }
    }
}

#[test]
fn headless_context_handles_missing_and_replaced_state() {
    use std::{cell::Cell, rc::Rc};
    let mut doc = rwg::Document::new();
    doc.load_html(CONTEXT_PAGE);
    doc.pump(&mut rwg::CrudeText);
    assert_eq!(doc.eval_script("api.has_window()").unwrap(), "false");
    let error = doc.eval_script("api.add(1,2)").unwrap_err();
    assert!(
        error.to_string().contains("missing document state"),
        "{error}"
    );
    doc.set_script_state(Rc::new(Cell::new(3_i32)));
    doc.set_script_state(Rc::new("other"));
    assert_eq!(doc.eval_script("api.add(1,2)").unwrap(), "6");
    doc.set_script_state(Rc::new(Cell::new(12_i32)));
    assert_eq!(doc.eval_script("api.math.current()").unwrap(), "12");
}

#[test]
fn imports_functions_and_classes() {
    let mut document = rwg::Document::new();
    document.load_html(
        r#"<script type="module">
            import { add, Counter, math } from "native_test";
            import * as native from "native_test";
            const a = new Counter(add(2, 3));
            const b = new Counter(4);
            a.add(b);
            a.value = 9;
            globalThis.nativeResult = [a.increment(1), a.value, a.label("v="), Counter.zero()];
            class Child extends Counter {}
            globalThis.nativeChild = new Child(7).increment(2);
            globalThis.ignoredType = typeof native.ignored;
            globalThis.hiddenTypes = [typeof native.hidden, typeof a.hidden];
            globalThis.nestedResult = math.double(6);
        </script>"#,
    );
    let mut measure = rwg::CrudeText;
    document.pump(&mut measure);
    assert_eq!(
        document.eval_script("nativeResult").unwrap(),
        r#"[10,10,"v=10",0]"#,
    );
    assert_eq!(document.eval_script("nativeChild").unwrap(), "9");
    assert_eq!(
        document.eval_script("ignoredType").unwrap(),
        r#""undefined""#
    );
    assert_eq!(
        document.eval_script("hiddenTypes").unwrap(),
        r#"["undefined","undefined"]"#,
    );
    assert_eq!(document.eval_script("nestedResult").unwrap(), "12");
}

#[test]
fn converts_supported_bridge_values() {
    let mut document = rwg::Document::new();
    document.load_html(
        r##"<script type="module">
            import {
                echo_length, echo_duration, echo_angle, echo_color, echo_date,
                move_point, byte_count, sum, optional, map_total, echo_value,
                increment_payload, checked,
            } from "native_test";
            import { answer } from "@app/default_app";
            const length = echo_length("12rem");
            const duration = echo_duration({ value: 250, unit: "ms" });
            const angle = echo_angle("0.5turn");
            const color = echo_color("#1234");
            const date = echo_date({ ms: 1000, hasTime: true, utc: true });
            const point = move_point({ x: 2, y: 3 }, 4);
            const bytes = byte_count(new Uint8Array([1, 2, 3]));
            const dynamic = echo_value({ length, nested: [true, null, 3] });
            globalThis.bridgeResult = {
                length, duration, angle, color, date, point, bytes,
                sum: sum([1, 2, 3]),
                none: optional(null),
                some: optional(7),
                map: map_total({ a: 2, b: 5 }),
                dynamic,
                payload: increment_payload({ name: "items", count: 4 }),
                answer: answer(),
            };
            try {
                echo_value(() => 1);
            } catch (error) {
                globalThis.functionError = String(error).includes("not supported");
            }
            try {
                checked(-1);
            } catch (error) {
                globalThis.resultError = error instanceof Error && error.message === "value must not be negative";
            }
        </script>"##,
    );
    let mut measure = rwg::CrudeText;
    document.pump(&mut measure);
    assert_eq!(
        document.eval_script("bridgeResult").unwrap(),
        r#"{"length":{"__rwgType":"length","value":12,"unit":"rem"},"duration":{"__rwgType":"duration","value":250,"unit":"ms"},"angle":{"__rwgType":"angle","value":0.5,"unit":"turn"},"color":{"__rwgType":"color","r":17,"g":34,"b":51,"a":68},"date":{"__rwgType":"date","ms":1000,"hasTime":true,"utc":true},"point":{"x":6,"y":3},"bytes":3,"sum":6,"some":7,"map":7,"dynamic":{"length":{"__rwgType":"length","value":12,"unit":"rem"},"nested":[true,null,3]},"payload":{"name":"items","count":5},"answer":42}"#,
    );
    assert_eq!(document.eval_script("functionError").unwrap(), "true");
    assert_eq!(document.eval_script("resultError").unwrap(), "true");
}
