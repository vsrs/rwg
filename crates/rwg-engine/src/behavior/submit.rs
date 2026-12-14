//! Submitting and cancelling (ADR-0189): Enter presses the default button,
//! Esc the cancel one, and a submit button closes a dialog with the value
//! of its fields - the same in the page and in a dialog's own window.
//!
//! **Scopes.** The nearest `<form>` or `<dialog>` around an element is its
//! scope; the document is, outside both. A dialog is an implicit form: its
//! fields need no `<form>`. Enter and Esc act in the focus's scope only,
//! never past it: Esc in a `<form>` in a dialog doesn't close the dialog.
//!
//! **Controls**, in their scope:
//! - `role=default`: what Enter presses (if the focus didn't take Enter); it
//!   submits;
//! - `role=cancel`: what Esc presses; in a dialog it cancels it;
//! - a submit button: in a form or a dialog, any `<button>` but a
//!   `type=button` / `reset` / `checkbox` / `radio` one (HTML's default
//!   type is `submit`), and `<input type=submit>`. A click listener's
//!   `preventDefault()` keeps it from submitting.
//!
//! **Submitting** a dialog closes it, its `returnValue` the JSON of its
//! fields with `$action`: the button's `id`, else its `name`, else `null`.
//! A `<form>` isn't submitted anywhere yet: its buttons do nothing more
//! than their listeners do - it's a scope for Enter / Esc, and its
//! `value`.

#[cfg(feature = "script")]
use crate::behavior::ScriptProperty;
use crate::behavior::{Behavior, BehaviorCtx};
use crate::events::{Event, EventKind, EventType};
use crate::{DocInner, Document};
use rwg_dom::{ButtonKind, Dom, InputKind, NodeId};
use rwg_value::Value;
use rwg_value::names::ident;

/// What a control does in its scope.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Act {
    Submit,
    Cancel,
}

fn tag(dom: &Dom, n: NodeId) -> Option<String> {
    dom.get(n)
        .and_then(|x| x.as_element())
        .map(|e| e.name.to_ascii_lowercase())
}

/// `n` is a scope: a `<form>` or a `<dialog>`.
fn is_scope(dom: &Dom, n: NodeId) -> bool {
    matches!(tag(dom, n).as_deref(), Some(ident::FORM | ident::DIALOG))
}

/// `n`'s scope: the nearest `<form>` / `<dialog>` above it, `None` for the
/// document.
pub(crate) fn scope_of(dom: &Dom, n: NodeId) -> Option<NodeId> {
    dom.ancestors(n).find(|&a| is_scope(dom, a))
}

/// What `n` does when pressed, in its scope `scope`.
fn act_of(dom: &Dom, n: NodeId, scope: Option<NodeId>) -> Option<Act> {
    let el = dom.get(n)?.as_element()?;
    match el.attr(ident::ROLE) {
        Some(r) if r.eq_ignore_ascii_case(ident::DEFAULT) => return Some(Act::Submit),
        Some(r) if r.eq_ignore_ascii_case(ident::CANCEL) => return Some(Act::Cancel),
        _ => {}
    }
    // only a form or a dialog is submitted
    scope?;
    let _ = el;
    // a `<button>`'s default type is `submit` (HTML)
    let submit = dom.button_kind(n) == Some(ButtonKind::Submit)
        || dom.input_kind(n) == Some(InputKind::Submit);
    submit.then_some(Act::Submit)
}

/// The element `scope` (the document's `<body>` for `None`) has for `act`:
/// its first `role=default` / `role=cancel` one, in the scope itself (not a
/// nested one), shown and enabled. No other button stands in: the first
/// submit button of a dialog may well be "Advanced...".
fn control_for(d: &DocInner, scope: Option<NodeId>, act: Act) -> Option<NodeId> {
    let root = scope.unwrap_or_else(|| d.body());
    let role = match act {
        Act::Submit => ident::DEFAULT,
        Act::Cancel => ident::CANCEL,
    };
    let usable = |n: NodeId| {
        scope_of(&d.dom, n) == scope
            && d.layout.get(n).is_some()
            && !d.dom.is_disabled(n)
            && !d.is_inert(n)
    };
    d.dom
        .descendants_iter(root)
        .filter(|&n| usable(n))
        .find(|&n| {
            d.dom
                .get_attribute(n, ident::ROLE)
                .is_some_and(|r| r.eq_ignore_ascii_case(role))
        })
}

/// The control a click at `target` presses in `scope`: the target or the
/// nearest element above it, below `scope`, that submits or cancels there.
fn pressed(dom: &Dom, target: NodeId, scope: NodeId) -> Option<(NodeId, Act)> {
    std::iter::once(target)
        .chain(dom.ancestors(target))
        .take_while(|&n| n != scope)
        .find_map(|n| {
            (scope_of(dom, n) == Some(scope))
                .then(|| act_of(dom, n, Some(scope)).map(|a| (n, a)))
                .flatten()
        })
        .filter(|&(n, _)| !dom.is_disabled(n))
}

/// `$action`: the pressed button's `id`, else its `name`.
fn action_of(dom: &Dom, button: Option<NodeId>) -> Value {
    button
        .and_then(|b| {
            dom.get_attribute(b, ident::ID)
                .filter(|s| !s.is_empty())
                .or_else(|| dom.get_attribute(b, ident::NAME).filter(|s| !s.is_empty()))
        })
        .map_or(Value::Null, Value::string)
}

impl DocInner {
    /// The fields of `scope` with `$action` for the pressed `button`, as
    /// JSON.
    pub(crate) fn submission(&mut self, scope: NodeId, button: Option<NodeId>) -> String {
        let mut value = self.form_value(scope);
        if let Value::Map(pairs) = &mut value {
            pairs.retain(|(k, _)| k.as_str() != Some("$action"));
            pairs.push((Value::string("$action"), action_of(&self.dom, button)));
        }
        value.to_json()
    }
}

impl Document {
    /// `button` submitted the dialog `dialog` (a click on it, or Enter): it
    /// closes with the JSON of its fields.
    pub(crate) fn submit(&mut self, dialog: NodeId, button: Option<NodeId>) {
        let json = self.inner.borrow_mut().submission(dialog, button);
        self.invoke(dialog, super::dialog::SUBMITTED, &[Value::string(&json)]);
    }

    /// Enter or Esc the focus didn't take (`Document::key_down`): press the
    /// focus's scope's default / cancel control - or, in a modal dialog
    /// with none for Esc, cancel it. `true` when something was pressed.
    pub(crate) fn scope_key(&mut self, key: &crate::Key) -> bool {
        use crate::NamedKey;
        let act = match key.named() {
            Some(NamedKey::Enter) => Act::Submit,
            Some(NamedKey::Escape) => Act::Cancel,
            _ => return false,
        };
        let focus = self.interaction.focus;
        let (scope, control, top_modal) = {
            let d = self.inner.borrow();
            // what takes Enter itself: a multi-line field, a button, a
            // link, a list
            if act == Act::Submit
                && let Some(f) = focus
                && let Some(t) = tag(&d.dom, f)
            {
                let takes = matches!(
                    t.as_str(),
                    ident::TEXTAREA | ident::BUTTON | ident::SELECT | ident::A
                ) || d.dom.input_kind(f).is_some_and(InputKind::is_button);
                if takes {
                    return false;
                }
            }
            let scope = match focus {
                Some(f) if is_scope(&d.dom, f) => Some(f),
                Some(f) => scope_of(&d.dom, f),
                // nothing focused: the top modal dialog, else the page
                None => d.modal.last().map(|&(m, _)| m),
            };
            let control = control_for(&d, scope, act);
            let top_modal = d.modal.last().map(|&(m, _)| m);
            (scope, control, top_modal)
        };
        if let Some(c) = control {
            self.dispatch_event(Event::new(EventKind::Click, c));
            return true;
        }
        // Esc in the top modal dialog itself (not a form in it): cancel it
        if act == Act::Cancel
            && let Some(s) = scope
            && Some(s) == top_modal
        {
            self.dialog_cancel(s);
            return true;
        }
        false
    }
}

impl Document {
    /// Esc in the dialog `dialog` itself, or its window's close button:
    /// its `role=cancel` button pressed, else `cancel` and closed.
    pub(crate) fn dialog_escape(&mut self, dialog: NodeId) {
        let control = control_for(&self.inner.borrow(), Some(dialog), Act::Cancel);
        match control {
            Some(c) => {
                self.dispatch_event(Event::new(EventKind::Click, c));
            }
            None => self.dialog_cancel(dialog),
        }
    }
}

/// What a click in `scope` (a form or a dialog behavior's element)
/// presses, as a default action: submit or cancel there.
pub(crate) fn on_scope_click(scope: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
    if !event.is(EventKind::Click) {
        return;
    }
    let Some((button, act)) = pressed(ctx.dom(), event.target, scope) else {
        return;
    };
    // a form's buttons are only clicked (no submitting forms yet)
    if tag(ctx.dom(), scope).as_deref() != Some(ident::DIALOG) {
        return;
    }
    match act {
        Act::Submit => ctx.post_default_action(move |doc| doc.submit(scope, Some(button))),
        Act::Cancel => ctx.post_default_action(move |doc| doc.dialog_cancel(scope)),
    }
}

/// `<form>` (ADR-0189): a scope for Enter / Esc, its buttons not
/// submitting anything yet; `value` is its fields.
#[derive(Default)]
pub(crate) struct Form;

impl Behavior for Form {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click)
    }

    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[ScriptProperty::read_write(ident::VALUE)];
        PROPS
    }

    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        (name == ident::VALUE).then(|| ctx.d.form_value(node))
    }

    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        (name == ident::VALUE).then(|| {
            ctx.d.set_form_value(node, value);
            Ok(())
        })
    }

    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        on_scope_click(node, event, ctx);
    }
}
