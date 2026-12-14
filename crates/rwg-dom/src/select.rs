//! Single-select data shared by layout and controls (ADR-0293).

use crate::{Dom, NodeId};
use rwg_value::names::ident;
use std::borrow::Cow;

impl Dom {
    /// Direct options and options in direct optgroups, in document order.
    /// Generated picker rows and unrelated/nested select subtrees are excluded.
    /// The iterator allocates no temporary collection.
    pub fn select_options(&self, select: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        self.children(select)
            .flat_map(move |child| {
                let group = self
                    .get(child)
                    .and_then(|n| n.as_element())
                    .is_some_and(|e| e.name == ident::OPTGROUP);
                std::iter::once(child).chain(self.children(child).take(if group {
                    usize::MAX
                } else {
                    0
                }))
            })
            .filter(|&node| {
                self.get(node)
                    .and_then(|n| n.as_element())
                    .is_some_and(|e| e.name == ident::OPTION)
            })
    }

    /// The source select of a direct option or an option in a direct optgroup.
    /// A generated option under rwg-picker has no source select.
    pub fn option_select(&self, option: NodeId) -> Option<NodeId> {
        if self.get(option)?.as_element()?.name != ident::OPTION {
            return None;
        }
        let mut parent = self.parent(option)?;
        if self.get(parent)?.as_element()?.name == ident::OPTGROUP {
            parent = self.parent(parent)?;
        }
        (self.get(parent)?.as_element()?.name == ident::SELECT).then_some(parent)
    }

    /// Display caption: a nonempty label attribute, otherwise trimmed text.
    /// The fallback keeps rwg's existing text normalization.
    pub fn option_label(&self, option: NodeId) -> Cow<'_, str> {
        self.get_attribute(option, ident::LABEL)
            .filter(|s| !s.is_empty())
            .map(Cow::Borrowed)
            .unwrap_or_else(|| Cow::Owned(self.text_content(option).trim().to_owned()))
    }

    /// Application value: value attribute, otherwise trimmed source text.
    /// A display label never replaces the text-derived value.
    pub fn option_value(&self, option: NodeId) -> Cow<'_, str> {
        self.get_attribute(option, ident::VALUE)
            .map(Cow::Borrowed)
            .unwrap_or_else(|| Cow::Owned(self.text_content(option).trim().to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(html: &str) -> Dom {
        let mut d = Dom::new();
        crate::html::parse_document(&mut d, html);
        d
    }

    #[test]
    fn source_options_exclude_generated_rows_and_nested_unrelated_trees() {
        let mut d = doc(
            "<select id=s><option id=a>A</option><optgroup id=g><option id=b>B</option></optgroup><div><option id=x>X</option></div><rwg-picker><optgroup><option id=r>R</option></optgroup></rwg-picker></select>",
        );
        // The parser repairs nested optgroups, but scripts can author this tree.
        let nested = d.create_element("optgroup");
        let option = d.create_element("option");
        d.set_attribute(option, "id", "n");
        d.append_child(nested, option);
        d.append_child(d.element_by_id("g").unwrap(), nested);
        let select = d.element_by_id("s").unwrap();
        let options = d.select_options(select).collect::<Vec<_>>();
        assert_eq!(
            options,
            [d.element_by_id("a").unwrap(), d.element_by_id("b").unwrap()]
        );
        for id in ["a", "b"] {
            assert_eq!(d.option_select(d.element_by_id(id).unwrap()), Some(select));
        }
        for id in ["s", "n", "x", "r"] {
            assert_eq!(d.option_select(d.element_by_id(id).unwrap()), None);
        }
    }

    #[test]
    fn empty_labels_fall_back_to_text_and_never_change_values() {
        let d = doc(
            "<select><option id=a label='Shown'> source </option><option id=b label='' value=''> fallback </option><option id=c> plain </option></select>",
        );
        let a = d.element_by_id("a").unwrap();
        assert_eq!(d.option_label(a), "Shown");
        assert_eq!(d.option_value(a), "source");
        let b = d.element_by_id("b").unwrap();
        assert_eq!(d.option_label(b), "fallback");
        assert_eq!(d.option_value(b), "");
        let c = d.element_by_id("c").unwrap();
        assert_eq!(d.option_label(c), "plain");
        assert_eq!(d.option_value(c), "plain");
    }

    #[test]
    fn group_disabled_applies_only_to_options_and_preserves_explicit_disabled() {
        let mut d = doc(
            "<select><optgroup id=g disabled><option id=a>A</option><option id=b disabled>B</option><input id=i></optgroup></select>",
        );
        let a = d.element_by_id("a").unwrap();
        let b = d.element_by_id("b").unwrap();
        let group = d.element_by_id("g").unwrap();
        assert!(d.is_disabled(a));
        let disabled = crate::compile_selectors(":disabled").unwrap();
        assert!(
            d.matches(a, &disabled),
            "selector agrees with inherited group disabled state"
        );
        assert!(d.is_disabled(b));
        assert!(!d.is_disabled(d.element_by_id("i").unwrap()));
        d.remove_attribute(group, "disabled");
        assert!(!d.is_disabled(a));
        assert!(d.is_disabled(b));
    }
}
