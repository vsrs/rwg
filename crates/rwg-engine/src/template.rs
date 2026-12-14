//! Inert native template recipes shared by optional source controls.

use crate::DocInner;
use rwg_dom::{Dom, NodeId, NodeKind};
use rwg_value::Value;
use rwg_value::names::ident;
use std::collections::HashMap;

pub(crate) fn lookup_value<'a>(data: &'a Value, field: &str) -> &'a Value {
    if field == "." {
        data
    } else {
        data.get(field)
            .or_else(|| field.parse::<usize>().ok().and_then(|i| data.at(i)))
            .unwrap_or(&Value::Null)
    }
}

#[derive(Clone)]
pub(crate) struct Recipe {
    kind: NodeKind,
    children: Vec<Recipe>,
}

impl Recipe {
    #[cfg(all(feature = "vtree", feature = "a11y"))]
    fn contains_field(&self) -> bool {
        matches!(&self.kind, NodeKind::Element(e) if e.attr(ident::FIELD).is_some())
            || self.children.iter().any(Self::contains_field)
    }
    #[cfg(all(feature = "vtree", feature = "a11y"))]
    pub(crate) fn caption(&self, data: &Value) -> String {
        fn find<'a>(recipe: &'a Recipe, id: &str) -> Option<&'a Recipe> {
            if matches!(&recipe.kind,NodeKind::Element(e)if e.attr(ident::ID)==Some(id)) {
                Some(recipe)
            } else {
                recipe.children.iter().find_map(|r| find(r, id))
            }
        }
        fn collect(recipe: &Recipe, data: &Value, out: &mut String) {
            match &recipe.kind {
                NodeKind::Text(s) => out.push_str(s),
                NodeKind::Element(e)
                    if matches!(
                        &*e.name,
                        ident::INPUT | ident::TEXTAREA | ident::SCRIPT | ident::STYLE
                    ) => {}
                NodeKind::Element(e) if e.attr(ident::ARIA_HIDDEN) == Some(ident::TRUE) => {}
                NodeKind::Element(e) if e.name == ident::IMG => {
                    out.push_str(e.attr(ident::ALT).unwrap_or(""))
                }
                NodeKind::Element(e) => {
                    if let Some(field) = e.attr(ident::FIELD)
                        && !recipe.children.iter().any(Recipe::contains_field)
                    {
                        let value = lookup_value(data, field);
                        if !matches!(value, Value::Null | Value::Undefined) {
                            out.push_str(&value.to_string());
                        }
                    } else {
                        for child in &recipe.children {
                            collect(child, data, out);
                        }
                    }
                }
                _ => {}
            }
        }
        fn label(recipe: &Recipe) -> Option<&Recipe> {
            for child in &recipe.children {
                if let NodeKind::Element(e) = &child.kind {
                    if e.attr(ident::ROLE) == Some(ident::LABEL) {
                        return Some(child);
                    }
                    if matches!(
                        &*e.name,
                        ident::UL
                            | ident::LI
                            | ident::INPUT
                            | ident::TEXTAREA
                            | ident::SELECT
                            | ident::BUTTON
                            | ident::TEMPLATE
                    ) {
                        continue;
                    }
                }
                if let Some(found) = label(child) {
                    return Some(found);
                }
            }
            None
        }
        let mut text = String::new();
        if let NodeKind::Element(e) = &self.kind {
            if let Some(ids) = e.attr(ident::ARIA_LABELLEDBY) {
                for id in ids.split_ascii_whitespace() {
                    if let Some(label) = find(self, id) {
                        collect(label, data, &mut text);
                        text.push(' ');
                    }
                }
            }
            if text.trim().is_empty()
                && let Some(label) = e.attr(ident::ARIA_LABEL)
            {
                text.push_str(label);
            }
        }
        if text.trim().is_empty() {
            collect(label(self).unwrap_or(self), data, &mut text);
        }
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    pub(crate) fn compile(dom: &Dom, node: NodeId) -> Result<Self, String> {
        Self::compile_at(dom, node, 0)
    }
    fn compile_at(dom: &Dom, node: NodeId, depth: usize) -> Result<Self, String> {
        if depth > 128 {
            return Err("template nesting exceeds 128 elements".into());
        }
        if dom
            .node(node)
            .as_element()
            .is_some_and(|e| matches!(&*e.name, ident::SCRIPT | ident::STYLE | ident::TEMPLATE))
        {
            return Err("row recipes cannot instantiate script, style or nested templates".into());
        }
        Ok(Self {
            kind: dom.node(node).kind.clone(),
            children: dom
                .children(node)
                .map(|c| Self::compile_at(dom, c, depth + 1))
                .collect::<Result<_, _>>()?,
        })
    }
    pub(crate) fn instantiate(
        &self,
        d: &mut DocInner,
        data: &Value,
        ids: &HashMap<String, String>,
    ) -> NodeId {
        let node = match &self.kind {
            NodeKind::Element(e) => {
                let n = d.dom.create_element(&e.name);
                for (key, value) in &e.attributes {
                    d.dom
                        .set_attribute(n, key, &scoped_attribute(key, value, ids));
                }
                n
            }
            NodeKind::Text(s) => d.dom.create_text(s.clone()),
            NodeKind::Comment(s) => d.dom.create_comment(s.clone()),
            _ => d.dom.create_fragment(),
        };
        for child in &self.children {
            let c = child.instantiate(d, data, ids);
            d.dom.append_child(node, c);
        }
        if let Some(field) = d.dom.get_attribute(node, ident::FIELD).map(str::to_string) {
            bind_field(d, node, lookup_value(data, &field));
        }
        node
    }
}

pub(crate) fn bind_field(d: &mut DocInner, node: NodeId, value: &Value) {
    // A real editor owns its draft and composition. Source refreshes must not
    // reset its selection, undo stack or native preedit.
    #[cfg(feature = "table")]
    if d.dom.has_state(node, rwg_dom::StateKind::TableEditing) {
        return;
    }
    #[cfg(feature = "vtree")]
    if d.dom.has_state(node, rwg_dom::StateKind::TreeEditing) {
        return;
    }
    let text = if matches!(value, Value::Null | Value::Undefined) {
        String::new()
    } else {
        value.to_string()
    };
    if d.dom
        .node(node)
        .as_element()
        .is_some_and(|e| e.name == ident::INPUT)
    {
        d.set_field(node, value);
    } else if d
        .dom
        .node(node)
        .as_element()
        .is_some_and(|e| e.name == ident::TEXTAREA)
    {
        match d.behavior_set_property(node, ident::VALUE, &Value::string(&text)) {
            Some(Ok(())) => {}
            Some(Err(message)) => d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
                rwg_diagnostics::DiagnosticLevel::Error,
                "engine.template",
                message,
            )),
            None => d.el_set_text_content(node, &text),
        }
    } else {
        // A cell containing explicit field-bound widgets is a column descriptor.
        let nested = d
            .dom
            .descendants_iter(node)
            .any(|n| d.dom.get_attribute(n, ident::FIELD).is_some());
        if !nested {
            d.el_set_text_content(node, &text);
        }
    }
}

pub(crate) fn scoped_attribute(name: &str, value: &str, ids: &HashMap<String, String>) -> String {
    match name {
        ident::ID | ident::FOR | ident::ARIA_ACTIVEDESCENDANT => {
            ids.get(value).cloned().unwrap_or_else(|| value.to_string())
        }
        ident::ARIA_LABELLEDBY
        | ident::ARIA_DESCRIBEDBY
        | "aria-controls"
        | "aria-owns"
        | "headers" => value
            .split_ascii_whitespace()
            .map(|id| ids.get(id).map_or(id, String::as_str))
            .collect::<Vec<_>>()
            .join(" "),
        ident::HREF if value.starts_with('#') => ids
            .get(&value[1..])
            .map_or_else(|| value.to_string(), |id| format!("#{id}")),
        _ => value.to_string(),
    }
}
