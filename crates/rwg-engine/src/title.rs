//! The document's title, as the window shows it (ADR-0216): `<title>`'s
//! text, or with markup inside (custom chrome, ADR-0058) its
//! `[role=label]`'s. One rule for setting it from Rust
//! ([`Document::set_title`]) and from script (`document.title = ...`).

use super::*;
use rwg_value::names::ident;

impl DocInner {
    /// The first `<title>` in the document, as found when a `<title>` last
    /// entered or left it ([`rwg_dom::Dom::title_epoch`]): a walk of the tree
    /// only then, not every time the title is asked for.
    fn title_node(&mut self) -> Option<NodeId> {
        let epoch = self.dom.title_epoch();
        if self.title_epoch != epoch {
            self.title_epoch = epoch;
            self.title_node = html::title_of(&self.dom, self.root);
        }
        self.title_node
    }

    /// `<title>`'s `[role=label]`, when it has markup.
    fn title_label(&self, title: NodeId) -> Option<NodeId> {
        self.dom
            .descendants_iter(title)
            .find(|&n| self.dom.get_attribute(n, ident::ROLE) == Some(ident::LABEL))
    }

    fn has_markup(&self, node: NodeId) -> bool {
        self.dom
            .children(node)
            .any(|c| self.dom.node(c).is_element())
    }

    /// The text the window shows (ADR-0216): white space collapsed, `None`
    /// when empty.
    pub(crate) fn title(&mut self) -> Option<String> {
        let node = self.title_node()?;
        let text = if self.has_markup(node) {
            match self.title_label(node) {
                Some(label) => self.dom.text_content(label),
                None => return self.title_fallback.clone(),
            }
        } else {
            self.dom.text_content(node)
        };
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        (!text.is_empty()).then_some(text)
    }

    /// Give the document `title` (ADR-0216): `<title>`'s text (a `<title>`
    /// made in `<head>`, or first in `<html>`, when there is none), or with
    /// markup its
    /// `[role=label]`'s; markup with no label keeps it as what the window
    /// shows, with a warning.
    pub(crate) fn set_title(&mut self, title: &str) {
        let node = match self.title_node() {
            Some(n) => n,
            None => {
                // in <head>, else first in <html>, before <body>
                let t = self.dom.create_element(ident::TITLE);
                let parent = self.html_element().map_or(self.root, |h| {
                    self.dom
                        .child_elements(h)
                        .find(|&c| {
                            self.dom
                                .node(c)
                                .as_element()
                                .is_some_and(|e| e.name == ident::HEAD)
                        })
                        .unwrap_or(h)
                });
                let first = self.dom.first_child(parent);
                self.dom.insert_before(parent, t, first);
                t
            }
        };
        if !self.has_markup(node) {
            self.el_set_text_content(node, title);
        } else if let Some(label) = self.title_label(node) {
            self.el_set_text_content(label, title);
        } else {
            self.title_fallback = Some(title.to_string());
            self.diagnostics.emit(Diagnostic::new(
                DiagnosticLevel::Warn,
                "engine.title",
                "<title> has markup and no [role=label] to put the title in",
            ));
        }
        self.dirty_flag.set(true);
    }
}

impl Document {
    /// The document's title as a window shows it (ADR-0216): `<title>`'s
    /// text, or, when `<title>` has markup (custom chrome, ADR-0058), its
    /// `[role=label]`'s; white space collapsed. `None` when there's no
    /// `<title>` or it's empty.
    pub fn title(&self) -> Option<String> {
        self.inner.borrow_mut().title()
    }

    /// Give the document a title - what `document.title = ...` does
    /// (ADR-0216): `<title>`'s text, made in `<head>` (or first in `<html>`)
    /// when missing; with
    /// markup in `<title>`, its `[role=label]`'s text. Markup with no label
    /// takes nothing (a warning, `engine.title`) and the window shows
    /// `title` anyway.
    pub fn set_title(&mut self, title: &str) {
        self.inner.borrow_mut().set_title(title);
    }

    /// The title, when it isn't the one this last returned - for a platform
    /// to set its window's text after a pump (ADR-0216). A title that went
    /// away isn't reported: the window keeps its text.
    pub fn take_title_change(&mut self) -> Option<String> {
        let mut d = self.inner.borrow_mut();
        let title = d.title()?;
        if d.title_reported.as_deref() == Some(title.as_str()) {
            return None;
        }
        d.title_reported = Some(title.clone());
        Some(title)
    }
}
