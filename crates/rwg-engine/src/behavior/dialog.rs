//! `<dialog>` (ADR-0185): `show()`, `showModal()`, `close(value)`,
//! `returnValue`. A modal dialog goes on top of a stack: `<html>` takes the
//! `rwg-modal` state and the top dialog `modal`, and the UA sheet makes
//! everything inert (`interactivity: inert`) but that dialog. Focus moves
//! into it, Esc fires `cancel` and closes it, and `close` hands focus back
//! to where it was.
//!
//! A dialog is an implicit form (ADR-0189): `value` is its named fields,
//! its submit / `role=default` button closes it with their JSON in
//! `returnValue`, its `role=cancel` one (or Esc) cancels it; how it closed
//! last is `closeReason` (`default`, `cancel`, `close`).

#[cfg(feature = "script")]
use crate::behavior::ScriptProperty;
use crate::behavior::{Behavior, BehaviorCtx, truthy};
use crate::events::{Event, EventKind, EventType};
use crate::{DocInner, Document};
use rwg_dom::{NodeId, StateKind};
use rwg_value::Value;
use rwg_value::names::ident;

/// The state `<html>` takes while a modal dialog is open.
const MODAL_PAGE: StateKind = StateKind::RwgModal;
/// The state the top modal dialog takes (`:modal`).
const MODAL: StateKind = StateKind::Modal;
/// The engine's own methods: submitted with this JSON (ADR-0189), and
/// cancelled - not for script.
pub(crate) const SUBMITTED: &str = "rwg:submit";
const CANCELLED: &str = "rwg:cancel";

impl DocInner {
    /// Open the dialog `node`: `open` set, and for a modal one, on top of
    /// the modal stack with the element focused now remembered.
    pub(crate) fn dialog_open(&mut self, node: NodeId, modal: bool) {
        self.el_set_attr(node, ident::OPEN, "");
        if modal && !self.modal.iter().any(|&(d, _)| d == node) {
            let back = self.focused;
            self.modal.push((node, back));
            self.modal_states();
        }
    }

    /// Close the dialog `node`; the element focus goes back to (if it was
    /// modal and that element remains), or `None` if it wasn't open.
    pub(crate) fn dialog_close(&mut self, node: NodeId) -> Option<Option<NodeId>> {
        self.dom.get_attribute(node, ident::OPEN)?;
        // off the stack first: the attribute's removal then finds nothing
        // modal to undo (`Dialog::attribute_changed` is for a removal from
        // outside)
        let back = self.dialog_unmodal(node);
        self.close_view(node);
        self.el_remove_attr(node, ident::OPEN);
        Some(back)
    }

    /// Take `node` off the modal stack; where focus goes back to.
    fn dialog_unmodal(&mut self, node: NodeId) -> Option<NodeId> {
        let at = self.modal.iter().position(|&(d, _)| d == node)?;
        let (_, back) = self.modal.remove(at);
        self.el_set_state(node, MODAL, false);
        self.modal_states();
        back.filter(|&b| self.dom.get(b).is_some())
    }

    /// `:modal` on the top dialog only, `rwg-modal` on `<html>` while any.
    fn modal_states(&mut self) {
        let top = self.modal.last().map(|&(d, _)| d);
        for (d, _) in self.modal.clone() {
            self.el_set_state(d, MODAL, Some(d) == top);
        }
        if let Some(html) = self.html_element() {
            self.el_set_state(html, MODAL_PAGE, top.is_some());
        }
    }

    /// `node`'s first focusable descendant, an `autofocus` one first.
    fn dialog_focus_target(&self, node: NodeId) -> NodeId {
        let focusable = |n: &NodeId| crate::events::is_focusable(&self.dom, *n);
        let mut all = self.dom.descendants_iter(node).filter(focusable);
        self.dom
            .descendants_iter(node)
            .filter(focusable)
            .find(|&n| self.dom.get_attribute(n, ident::AUTOFOCUS).is_some())
            .or_else(|| all.next())
            .unwrap_or(node)
    }
}

impl Document {
    /// After a modal dialog opened: focus into it.
    fn dialog_opened(&mut self, node: NodeId) {
        let target = self.inner.borrow().dialog_focus_target(node);
        let ring = self.interaction.keyboard_last;
        self.set_focus(Some(target), ring);
    }

    /// `cancel` at the dialog `node`, then closed unless cancelled: Esc in
    /// a modal one, its `role=cancel` button (ADR-0189), its window's close
    /// button (ADR-0188).
    pub(crate) fn dialog_cancel(&mut self, node: NodeId) {
        if self.dispatch_event(Event::new(EventKind::Cancel, node).no_bubble()) {
            return;
        }
        if self.invoke(node, CANCELLED, &[]).is_none() {
            // no behavior (yet): closed all the same
            let back = self.inner.borrow_mut().dialog_close(node);
            if let Some(back) = back {
                self.dialog_closed(node, back);
            }
        }
    }

    /// After a dialog closed: focus back, then `close`.
    fn dialog_closed(&mut self, node: NodeId, back: Option<NodeId>) {
        if let Some(b) = back {
            let ring = self.interaction.keyboard_last;
            self.set_focus(Some(b), ring);
        } else if self
            .interaction
            .focus
            .is_some_and(|f| f == node || self.inner.borrow().dom.ancestors(f).any(|a| a == node))
        {
            self.set_focus(None, false);
        }
        self.dispatch_event(
            Event::new(EventKind::Close, node)
                .no_bubble()
                .not_cancelable(),
        );
    }
}

/// How a dialog closed last (`dialog.closeReason`, ADR-0189).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum CloseReason {
    /// still open, or never closed
    #[default]
    None,
    /// one of its buttons submitted it
    Default,
    /// Esc, a `role=cancel` button, its window's close button
    Cancel,
    /// `close()`, or `open` removed
    Close,
}

impl CloseReason {
    /// The script's string: `""`, `"default"`, `"cancel"`, `"close"`.
    pub const fn as_str(self) -> &'static str {
        match self {
            CloseReason::None => "",
            CloseReason::Default => ident::DEFAULT,
            CloseReason::Cancel => ident::CANCEL,
            CloseReason::Close => ident::CLOSE,
        }
    }
}

#[derive(Default)]
pub(crate) struct Dialog {
    return_value: String,
    /// how it closed last
    close_reason: CloseReason,
}

impl Dialog {
    fn close(
        &mut self,
        node: NodeId,
        value: Option<String>,
        reason: CloseReason,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        if ctx.dom().get_attribute(node, ident::OPEN).is_none() {
            return;
        }
        self.close_reason = reason;
        if let Some(v) = value {
            self.return_value = v;
        }
        if let Some(back) = ctx.d.dialog_close(node) {
            ctx.post(move |doc| doc.dialog_closed(node, back));
        }
    }
}

impl Behavior for Dialog {
    fn wants_event(&self, ty: &EventType) -> bool {
        ty.is(EventKind::Click)
    }

    #[cfg(feature = "script")]
    fn script_methods(&self) -> &'static [&'static str] {
        &["show", "showModal", ident::CLOSE]
    }

    #[cfg(feature = "script")]
    fn script_properties(&self) -> &'static [ScriptProperty] {
        const PROPS: &[ScriptProperty] = &[
            ScriptProperty::read_write("returnValue"),
            ScriptProperty::read_write(ident::OPEN),
            ScriptProperty::read_write(ident::VALUE),
            ScriptProperty::read_only("closeReason"),
        ];
        PROPS
    }

    fn invoke(
        &mut self,
        node: NodeId,
        method: &str,
        args: &[Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<Value, String>> {
        match method {
            "show" => {
                if ctx.dom().get_attribute(node, ident::OPEN).is_none() {
                    self.close_reason = CloseReason::None;
                    ctx.d.dialog_open(node, false);
                    window_view(node, args.first(), false, ctx);
                }
            }
            "showModal" => {
                let open = ctx.dom().get_attribute(node, ident::OPEN).is_some();
                if open && !ctx.d.modal.iter().any(|&(d, _)| d == node) {
                    return Some(Err(
                        "InvalidStateError: the dialog is already open, not modal".into(),
                    ));
                }
                if !open {
                    self.close_reason = CloseReason::None;
                    ctx.d.dialog_open(node, true);
                    window_view(node, args.first(), true, ctx);
                    ctx.post(move |doc| doc.dialog_opened(node));
                }
            }
            ident::CLOSE => {
                let value = args.first().and_then(|v| match v {
                    Value::Undefined | Value::Null => None,
                    other => Some(text(other)),
                });
                self.close(node, value, CloseReason::Close, ctx);
            }
            SUBMITTED => {
                let json = args.first().map(text);
                self.close(node, json, CloseReason::Default, ctx);
            }
            CANCELLED => self.close(node, None, CloseReason::Cancel, ctx),
            _ => return None,
        }
        Some(Ok(Value::Undefined))
    }

    fn get_property(
        &mut self,
        node: NodeId,
        name: &str,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Value> {
        match name {
            "returnValue" => Some(Value::string(&self.return_value)),
            ident::OPEN => Some(Value::Bool(
                ctx.dom().get_attribute(node, ident::OPEN).is_some(),
            )),
            ident::VALUE => Some(ctx.d.form_value(node)),
            "closeReason" => Some(Value::string(self.close_reason.as_str())),
            _ => None,
        }
    }

    fn set_property(
        &mut self,
        node: NodeId,
        name: &str,
        value: &Value,
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<(), String>> {
        match name {
            "returnValue" => self.return_value = text(value),
            // like the attribute: shown non-modal, or closed
            ident::OPEN if truthy(value) => ctx.d.dialog_open(node, false),
            ident::OPEN => self.close(node, None, CloseReason::Close, ctx),
            ident::VALUE => ctx.d.set_form_value(node, value),
            _ => return None,
        }
        Some(Ok(()))
    }

    fn attribute_changed(
        &mut self,
        node: NodeId,
        name: &str,
        _old: Option<&str>,
        new: Option<&str>,
        ctx: &mut BehaviorCtx<'_>,
    ) {
        // `open` removed from outside: no longer modal
        if name == ident::OPEN && new.is_none() {
            if self.close_reason == CloseReason::None {
                self.close_reason = CloseReason::Close;
            }
            ctx.d.close_view(node);
            let back = ctx.d.dialog_unmodal(node);
            if back.is_some() {
                ctx.post(move |doc| doc.dialog_closed(node, back));
            }
        }
    }

    /// A dialog `window.showModal` made opens now (ADR-0189), its fields
    /// filled from `options.value` once theirs attach too.
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        let Some(at) = ctx.d.pending_modal.iter().position(|(n, _)| *n == node) else {
            return;
        };
        let (_, options) = ctx.d.pending_modal.remove(at);
        let _ = self.invoke(node, "showModal", std::slice::from_ref(&options), ctx);
        if let Some(value) = options.get(ident::VALUE).cloned() {
            ctx.post(move |doc| {
                doc.inner.borrow_mut().set_form_value(node, &value);
            });
        }
    }

    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.d.close_view(node);
        ctx.d.dialog_unmodal(node);
    }

    // Esc is the focus's scope's (`submit::Document::scope_key`): in a
    // `<form>` in the dialog, it's the form's
    fn on_event(&mut self, node: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        super::submit::on_scope_click(node, event, ctx);
    }
}

/// `show` / `showModal`'s `{ window: true, title }` (ADR-0188): the dialog
/// in a window of its own when the host makes them, titled `title`, else
/// its `title` attribute. Without host support it stays in the page.
fn window_view(node: NodeId, options: Option<&Value>, modal: bool, ctx: &mut BehaviorCtx<'_>) {
    let Some(options) = options else { return };
    if !(ctx.d.window_views || ctx.d.dialog_views)
        || !options.get(ident::WINDOW).is_some_and(truthy)
    {
        return;
    }
    let title = options
        .get(ident::TITLE)
        .map(text)
        .or_else(|| {
            ctx.dom()
                .get_attribute(node, ident::TITLE)
                .map(str::to_string)
        })
        .unwrap_or_default();
    ctx.d.open_view(node, title, modal);
}

/// A script value as `returnValue` text.
fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
        Value::Int64(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        _ => String::new(),
    }
}
