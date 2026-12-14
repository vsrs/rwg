//! An element's fields as one value (ADR-0189): everything named in a
//! `<dialog>` is an implicit form, no `<form>` needed. Its value is an
//! object of `name -> value`:
//!
//! - a text field, a `<select>`, a `<textarea>`: its text;
//! - `type=number` / `range`: a number (`null` when empty);
//! - a checkbox: `true` / `false`; with a `value`, that text when checked;
//! - a radio group: the checked one's `value` (`true` without one), `null`
//!   when none is;
//! - a named element with named fields inside: their object, nested;
//! - another named element: its behavior's `value` property, if it has one.
//!
//! Buttons and nameless elements aren't in it; with two fields of one
//! name, the first one's value is (a radio group's, the checked one's).
//! Setting a value fills the fields back, without `input` / `change`
//! (like a script's `el.value = ...`).

use crate::DocInner;
use rwg_dom::{InputKind, NodeId, StateKind};
use rwg_value::Value;
use rwg_value::names::ident;

/// `n`'s tag, lowercased.
fn tag(d: &DocInner, n: NodeId) -> String {
    d.dom
        .get(n)
        .and_then(|x| x.as_element())
        .map(|e| e.name.to_ascii_lowercase())
        .unwrap_or_default()
}

/// A form control: what has a value of its own, whatever's inside it.
fn is_control(tag: &str) -> bool {
    matches!(
        tag,
        ident::INPUT | ident::SELECT | ident::TEXTAREA | ident::BUTTON
    )
}

/// Script text for a value written to a field.
fn text(v: &Value) -> String {
    match v {
        Value::Undefined | Value::Null => String::new(),
        Value::String(s) => s.to_string(),
        other => other.to_string(),
    }
}

impl DocInner {
    /// The named elements under `scope`, in document order, not entering a
    /// named one (its own fields are its value), nor another form or dialog
    /// (its fields are its own, ADR-0189).
    fn named_in(&self, scope: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = self.dom.children(scope).collect();
        stack.reverse();
        while let Some(n) = stack.pop() {
            let Some(el) = self.dom.get(n).and_then(|x| x.as_element()) else {
                continue;
            };
            if el.attr(ident::NAME).is_some_and(|s| !s.is_empty()) {
                out.push(n);
                continue;
            }
            if el.name.eq_ignore_ascii_case(ident::FORM)
                || el.name.eq_ignore_ascii_case(ident::DIALOG)
            {
                continue;
            }
            let at = stack.len();
            stack.extend(self.dom.children(n));
            stack[at..].reverse();
        }
        out
    }

    /// The value of the fields named under `root` (module docs).
    pub(crate) fn form_value(&mut self, root: NodeId) -> Value {
        let mut out: Vec<(Value, Value)> = Vec::new();
        for n in self.named_in(root) {
            let Some(v) = self.field_value(n) else {
                continue;
            };
            let name = self.dom.get_attribute(n, ident::NAME).unwrap_or_default();
            match out.iter_mut().find(|(k, _)| k.as_str() == Some(name)) {
                // a radio group: the checked one's, after unchecked ones
                Some((_, have)) if matches!(have, Value::Null) => *have = v,
                Some(_) => {}
                None => out.push((Value::string(name), v)),
            }
        }
        Value::Map(out)
    }

    /// One named element's value; `None` when it has none (a button).
    pub(crate) fn field_value(&mut self, n: NodeId) -> Option<Value> {
        let tag = tag(self, n);
        let attr = |d: &Self, a: &str| d.dom.get_attribute(n, a).map(str::to_string);
        Some(match tag.as_str() {
            ident::BUTTON => return None,
            ident::INPUT => match self.dom.input_kind(n).unwrap_or(InputKind::Text) {
                k if k.is_button() || k == InputKind::Image => return None,
                InputKind::Checkbox => {
                    match (
                        self.dom.has_state(n, StateKind::Checked),
                        attr(self, ident::VALUE),
                    ) {
                        (false, _) => Value::Bool(false),
                        (true, Some(v)) => Value::string(&v),
                        (true, None) => Value::Bool(true),
                    }
                }
                InputKind::Radio => {
                    match (
                        self.dom.has_state(n, StateKind::Checked),
                        attr(self, ident::VALUE),
                    ) {
                        (false, _) => Value::Null,
                        (true, Some(v)) => Value::string(&v),
                        (true, None) => Value::Bool(true),
                    }
                }
                InputKind::Number | InputKind::Range => {
                    let raw = attr(self, ident::VALUE).unwrap_or_default();
                    let raw = raw.trim();
                    if raw.is_empty() {
                        Value::Null
                    } else if let Ok(i) = raw.parse::<i32>() {
                        Value::Int(i)
                    } else if let Ok(f) = raw.parse::<f64>() {
                        Value::Float(f)
                    } else {
                        Value::string(raw)
                    }
                }
                _ => Value::string(attr(self, ident::VALUE).unwrap_or_default()),
            },
            ident::SELECT => Value::string(attr(self, ident::VALUE).unwrap_or_default()),
            ident::TEXTAREA => self
                .behavior_get_property(n, ident::VALUE)
                .unwrap_or_else(|| Value::string(self.dom.text_content(n))),
            _ if !self.named_in(n).is_empty() => self.form_value(n),
            _ => self.behavior_get_property(n, ident::VALUE)?,
        })
    }

    /// Fill the fields named under `root` from `value`, an object as
    /// [`Self::form_value`] gives; names it doesn't have are left as they
    /// are.
    pub(crate) fn set_form_value(&mut self, root: NodeId, value: &Value) {
        let Value::Map(pairs) = value else { return };
        let named = self.named_in(root);
        for (k, v) in pairs {
            let name = match k {
                Value::String(s) => s.to_string(),
                other => other.to_string(),
            };
            let fields: Vec<NodeId> = named
                .iter()
                .copied()
                .filter(|&n| self.dom.get_attribute(n, ident::NAME) == Some(name.as_str()))
                .collect();
            for f in fields {
                self.set_field(f, v);
            }
        }
    }

    pub(crate) fn set_field(&mut self, n: NodeId, v: &Value) {
        let tag = tag(self, n);
        match tag.as_str() {
            ident::BUTTON => {}
            ident::INPUT => match self.dom.input_kind(n).unwrap_or(InputKind::Text) {
                k if k.is_button() || k == InputKind::Image => {}
                // every radio of the group is set: the one whose `value`
                // it is goes on, the rest off
                InputKind::Checkbox | InputKind::Radio => {
                    let own = self.dom.get_attribute(n, ident::VALUE).map(str::to_string);
                    let on = match (v, own) {
                        (Value::Bool(b), _) => *b,
                        (Value::Undefined | Value::Null, _) => false,
                        (v, Some(own)) => text(v) == own,
                        (Value::Int(i), None) => *i != 0,
                        (v, None) => !matches!(text(v).as_str(), "" | ident::FALSE | "0"),
                    };
                    self.el_set_state(n, StateKind::Checked, on);
                }
                _ => self.el_set_attr(n, ident::VALUE, &text(v)),
            },
            ident::SELECT => self.el_set_attr(n, ident::VALUE, &text(v)),
            ident::TEXTAREA => {
                let _ = self.behavior_set_property(n, ident::VALUE, &Value::string(text(v)));
            }
            _ if matches!(v, Value::Map(_)) && !self.named_in(n).is_empty() => {
                self.set_form_value(n, v)
            }
            _ if !is_control(&tag) => {
                let _ = self.behavior_set_property(n, ident::VALUE, v);
            }
            _ => {}
        }
    }
}
