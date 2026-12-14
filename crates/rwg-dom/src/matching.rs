//! `querySelector` / `querySelectorAll` / `matches` / `closest` over the arena.
//!
//! Thin glue: compile a selector list with [`rwg_css::selector`], then test
//! elements via the `ElementRef` adapter on `ElementCursor`.
//!
//! [`Dom::query_selector`] and [`Dom::query_selector_all`] first materialize
//! all descendants in a `Vec` through [`Dom::descendants`], then match them.
//! Finding the first match can stop matching early, but the whole subtree
//! has already been collected. [`Dom::closest`] walks parent links directly;
//! [`Dom::matches`] tests the supplied element. There is no DOM query index;
//! the per-frame cascade has its own path (`rwg_css::cascade`).

use crate::tree::{Dom, NodeId};
use rwg_css::selector::{SelectorList, matches as sel_matches, parse_selector_list};

/// Parse `selectors` once; returns `None` on a syntax error (callers may choose
/// to treat that as "matches nothing"). [`try_compile`] says why.
pub fn compile(selectors: &str) -> Option<SelectorList> {
    parse_selector_list(selectors).ok()
}

/// A selector that doesn't parse (ADR-0164): the text and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectorError {
    pub selector: String,
    pub message: String,
}

impl std::fmt::Display for SelectorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "'{}' is not a valid selector: {}",
            self.selector, self.message
        )
    }
}

impl std::error::Error for SelectorError {}

/// [`compile`], with the error.
pub fn try_compile(selectors: &str) -> Result<SelectorList, SelectorError> {
    parse_selector_list(selectors).map_err(|e| SelectorError {
        selector: selectors.to_string(),
        message: e.0,
    })
}

impl Dom {
    /// Does `id` match any selector in `list`?
    pub fn matches(&self, id: NodeId, list: &SelectorList) -> bool {
        if !self.node(id).is_element() {
            return false;
        }
        let c = self.cursor(id);
        list.0
            .iter()
            .any(|s| s.has_pseudo_element.is_none() && sel_matches(s, c))
    }

    /// First descendant of `scope` (pre-order) matching `list`.
    pub fn query_selector(&self, scope: NodeId, list: &SelectorList) -> Option<NodeId> {
        self.descendants(scope)
            .into_iter()
            .find(|&n| self.node(n).is_element() && self.matches(n, list))
    }

    /// All descendants of `scope` (pre-order) matching `list`.
    pub fn query_selector_all(&self, scope: NodeId, list: &SelectorList) -> Vec<NodeId> {
        self.descendants(scope)
            .into_iter()
            .filter(|&n| self.node(n).is_element() && self.matches(n, list))
            .collect()
    }

    /// `id` or its nearest ancestor matching `list`.
    pub fn closest(&self, id: NodeId, list: &SelectorList) -> Option<NodeId> {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if self.node(c).is_element() && self.matches(c, list) {
                return Some(c);
            }
            cur = self.parent(c);
        }
        None
    }
}

/// Convenience: compile + query in one call.
pub fn query_all_in(dom: &Dom, scope: NodeId, selectors: &str) -> Vec<NodeId> {
    match compile(selectors) {
        Some(list) => dom.query_selector_all(scope, &list),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_closest() {
        let mut d = Dom::new();
        let root = d.document();
        let section = d.create_element("section");
        d.set_attribute(section, "class", "wrap");
        d.append_child(root, section);
        let a = d.create_element("a");
        d.set_attribute(a, "href", "#");
        d.append_child(section, a);
        let span = d.create_element("span");
        d.append_child(a, span);

        let list = compile("section.wrap a[href]").unwrap();
        assert_eq!(d.query_selector(root, &list), Some(a));
        assert_eq!(d.query_selector_all(root, &list), vec![a]);

        let anchors = compile("a").unwrap();
        assert_eq!(d.closest(span, &anchors), Some(a));
    }

    #[test]
    fn query_all_matches_and_closest_none() {
        let mut d = Dom::new();
        let root = d.document();
        let ul = d.create_element("ul");
        d.append_child(root, ul);
        for i in 0..4 {
            let li = d.create_element("li");
            if i % 2 == 0 {
                d.set_attribute(li, "class", "even");
            }
            d.append_child(ul, li);
        }
        let even = compile("li.even").unwrap();
        assert_eq!(d.query_selector_all(root, &even).len(), 2);
        assert!(d.matches(d.query_selector(root, &even).unwrap(), &even));
        // closest returns None when nothing up the chain matches
        let none = compile(".nope").unwrap();
        assert_eq!(d.closest(ul, &none), None);
        // a text node never matches
        let t = d.create_text("x");
        d.append_child(ul, t);
        assert!(!d.matches(t, &compile("*").unwrap()));
    }

    #[test]
    fn query_all_in_bad_selector_is_empty() {
        let mut d = Dom::new();
        let root = d.document();
        let a = d.create_element("a");
        d.append_child(root, a);
        assert!(compile("::: bad").is_none());
        assert!(query_all_in(&d, root, "::: bad").is_empty());
        assert_eq!(query_all_in(&d, root, "a").len(), 1);
    }
}
