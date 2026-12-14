use rwg::dom::NodeId;
use rwg::{Behavior, BehaviorCtx, Document, Value};

struct EchoService;

impl Behavior for EchoService {
    // JavaScript also sees these as the element's own methods: `el.echo(...)`.
    fn script_methods(&self) -> &'static [&'static str] {
        &["echo"]
    }

    fn invoke(
        &mut self,
        _node: NodeId,
        method: &str,
        args: &[Value],
        _ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        if method != "echo" {
            return None; // Let another behavior handle the method.
        }
        let [Value::String(text)] = args else {
            // Thrown in JavaScript as an `Error` with this message.
            return Some(Err("echo expects one string".into()));
        };
        Some(Ok(Value::string(text.trim())))
    }
}

pub fn install(document: &mut Document) {
    document.register_behavior("echo-service", |_| EchoService);
}
