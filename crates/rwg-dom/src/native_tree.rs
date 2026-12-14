//! Structural rules for authored ul/li trees, shared by boxes and a11y.

use crate::{Dom, NodeId};
use rwg_value::names::ident;

impl Dom {
    /// An item's composition role, without entering its child group or controls.
    pub fn tree_role(&self, item: NodeId, role: &str) -> Option<NodeId> {
        self.tree_role_with(item, role, |_| true)
    }
    /// Resolve a role while respecting additional engine-owned control boundaries.
    pub fn tree_role_with(
        &self,
        item: NodeId,
        role: &str,
        descend: impl Fn(NodeId) -> bool,
    ) -> Option<NodeId> {
        let group = self.tree_group(item);
        let mut work: Vec<_> = self.children_rev(item).collect();
        while let Some(n) = work.pop() {
            if Some(n) == group || self.is_tree_root(n) {
                continue;
            }
            if self.get_attribute(n, ident::ROLE) == Some(role) {
                return Some(n);
            }
            if descend(n)
                && self.get(n).and_then(|n| n.as_element()).is_some_and(|e| {
                    !matches!(
                        &*e.name,
                        ident::INPUT
                            | ident::TEXTAREA
                            | ident::SELECT
                            | ident::BUTTON
                            | ident::TEMPLATE
                    )
                })
            {
                work.extend(self.children_rev(n));
            }
        }
        None
    }
    /// Whether this node starts an independent native tree.
    pub fn is_tree_root(&self, node: NodeId) -> bool {
        self.get(node)
            .and_then(|n| n.as_element())
            .is_some_and(|e| {
                e.name == ident::UL
                    && e.attr(ident::TYPE)
                        .is_some_and(|s| s.eq_ignore_ascii_case(ident::TREE))
            })
    }

    /// The nearest enclosing native tree, including `node` itself.
    pub fn tree_root(&self, node: NodeId) -> Option<NodeId> {
        std::iter::once(node)
            .chain(self.ancestors(node))
            .find(|&n| self.is_tree_root(n))
    }

    /// The authored child group of an item. Independent nested trees are captions.
    pub fn tree_group(&self, item: NodeId) -> Option<NodeId> {
        if !self
            .get(item)
            .and_then(|n| n.as_element())
            .is_some_and(|e| e.name == ident::LI)
        {
            return None;
        }
        self.children(item).find(|&n| {
            self.get(n)
                .and_then(|n| n.as_element())
                .is_some_and(|e| e.name == ident::UL)
                && !self.is_tree_root(n)
        })
    }

    pub(crate) fn tree_child_shown(&self, parent: NodeId, child: NodeId) -> bool {
        if self.get_attribute(parent, ident::EXPANDED).is_some()
            || self.tree_group(parent) != Some(child)
        {
            return true;
        }
        self.tree_root(parent).is_none()
    }

    /// Whether every authored tree ancestor permits this node to be shown.
    pub fn tree_item_shown(&self, node: NodeId) -> bool {
        std::iter::once(node)
            .chain(self.ancestors(node))
            .all(|n| self.parent(n).is_none_or(|p| self.tree_child_shown(p, n)))
    }
}
