//! A graphing calculator in rwg: the page is HTML, CSS and JSX components;
//! the arithmetic and the plot are Rust.
//!
//! - `src/page.html` - the window: a title bar with the system's buttons
//!   over Mica, the display, the keypad, the plot and the history, each a
//!   component; their events bubble to `<calc-app>`, which holds the state.
//! - [`calc`] - expressions, variables and functions parsed and evaluated
//!   in Rust, called from the page as `calc.run(text)` ([`expose`]).
//! - [`plot`] - `<plot-view>`, a native element drawn with vector paths
//!   (ADR-0273), sampled on a worker thread.
//! - [`Assets`] - the icons, built into the binary and served as
//!   `app:///name.png`.

pub mod calc;
pub mod plot;

use std::cell::RefCell;

use rwg::resources::{AppAssets, Response};
use rwg::{Document, Value};

pub const PAGE: &str = include_str!("page.html");

/// The icons the page names as `app:///...`, in the binary.
pub struct Assets;

const ASSETS: &[(&str, &[u8])] = &[
    ("logo.png", include_bytes!("../assets/logo.png")),
    ("backspace.png", include_bytes!("../assets/backspace.png")),
    ("copy.png", include_bytes!("../assets/copy.png")),
    ("history.png", include_bytes!("../assets/history.png")),
    ("graph.png", include_bytes!("../assets/graph.png")),
];

impl AppAssets for Assets {
    fn get(&self, path: &str) -> Option<Response> {
        let path = path.trim_start_matches('/');
        ASSETS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Response::new(bytes.to_vec(), Some("image/png".to_owned())))
    }
}

thread_local! {
    /// The names the user defined: one session for the thread's
    /// documents, read by the page's functions and `<plot-view>`.
    static SESSION: RefCell<calc::Session> = RefCell::default();
}

/// `f` with the session.
pub fn with_session<R>(f: impl FnOnce(&mut calc::Session) -> R) -> R {
    SESSION.with(|s| f(&mut s.borrow_mut()))
}

/// What `calc.evaluate(text)` and `calc.run(text)` answer the page:
/// `{ ok, kind, text, name, params, error }` - `kind` is `value` (its
/// `text` for the display), `plot` (a function of `x`), `variable`
/// (`name` and its value's `text`) or `function` (`name`, `params`);
/// `error` says why not.
fn answer(outcome: Result<calc::Outcome, calc::Error>) -> Value {
    use calc::Outcome;
    let field = |k: &str, v: Value| (Value::string(k), v);
    let (kind, text, name, params) = match &outcome {
        Ok(Outcome::Value(v)) => ("value", calc::format(*v), "", Vec::new()),
        Ok(Outcome::Plot) => ("plot", String::new(), "", Vec::new()),
        Ok(Outcome::Variable(n, v)) => ("variable", calc::format(*v), n.as_str(), Vec::new()),
        Ok(Outcome::Function(n, p)) => ("function", String::new(), n.as_str(), p.clone()),
        Err(_) => ("", String::new(), "", Vec::new()),
    };
    let error = outcome
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    Value::Map(vec![
        field("ok", Value::Bool(outcome.is_ok())),
        field("kind", Value::string(kind)),
        field("text", Value::string(text)),
        field("name", Value::string(name)),
        field(
            "params",
            Value::Array(params.iter().map(Value::string).collect()),
        ),
        field("error", Value::string(error)),
    ])
}

/// What `text` is, keeping nothing: for the preview as it's typed.
pub fn evaluate(text: &str) -> Value {
    answer(with_session(|s| s.check(text)))
}

/// Run `text`: a definition is kept.
pub fn run(text: &str) -> Value {
    answer(with_session(|s| s.run(text)))
}

/// The page's Rust functions, for every document of this thread:
/// `calc.evaluate(text)` (a preview), `calc.run(text)` (keeps a
/// definition), `calc.copy(text)` (to the clipboard).
pub fn expose() {
    let text = |args: &[Value]| {
        args.first()
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    rwg::expose("calc.evaluate", move |_, args| Ok(evaluate(&text(args)))).expect("a dotted path");
    rwg::expose("calc.run", move |_, args| Ok(run(&text(args)))).expect("a dotted path");
    rwg::expose("calc.copy", move |_, args| {
        use rwg::clipboard::Clipboard;
        rwg::clipboard::system(None)
            .set_text(&text(args))
            .map(|()| Value::Undefined)
            .map_err(|e| format!("{e:?}"))
    })
    .expect("a dotted path");
}

/// Everything the page needs from Rust, for `document`: the functions,
/// the assets and `<plot-view>`.
pub fn install(document: &mut Document) {
    plot::install(document);
    // Both halves of f(x) open the same panel. The split button handles
    // its arrow, Alt+Down and F4. A primary click also opens the menu.
    document.on_window(rwg::events::EventKind::Click, |ctx, event| {
        let owner = event.target;
        if ctx.dom().get_attribute(owner, "id") == Some("more") {
            ctx.post(move |doc| {
                doc.open_popup(owner);
            });
        }
    });
}
