//! Native tree selection intents, independent of virtual source support.
use crate::{node::PlatformNode_Impl, util::*};
use windows::core::*;

pub(crate) fn is_native_tree(node: accesskit_consumer::NodeRef<'_>) -> bool {
    node.class_name()
        .is_some_and(|s| s == "rwg.tree" || s.starts_with("rwg.virtual-tree:"))
}
pub(crate) fn items(node: accesskit_consumer::NodeRef<'_>) -> Vec<accesskit_consumer::NodeRef<'_>> {
    let mut work: Vec<_> = node.children().collect();
    let mut result = Vec::new();
    while let Some(n) = work.pop() {
        if n.role() == accesskit::Role::Tree {
            continue;
        }
        work.extend(n.children());
        if n.role() == accesskit::Role::TreeItem {
            result.push(n);
        }
    }
    result
}

#[derive(Clone, Copy, Debug)]
pub enum TreeSelectionAction {
    Select,
    Add,
    Remove,
}
#[derive(Clone, Debug)]
pub struct TreeSelectionRequest {
    pub node: accesskit::NodeId,
    pub action: TreeSelectionAction,
}
pub trait TreeActionHandler: accesskit::ActionHandler {
    fn tree_selection(&mut self, request: TreeSelectionRequest);
    #[cfg(feature = "vtree")]
    fn tree_action(&mut self, request: crate::TreeRequest);
    fn tree_error(&mut self, message: String);
}
impl PlatformNode_Impl {
    pub(crate) fn tree_selection(&self, action: TreeSelectionAction) -> Result<bool> {
        let intent = self.resolve_with_context(|node, context| {
            if node.role() != accesskit::Role::TreeItem
                || !context.action_handler.supports_tree_actions()
            {
                return Ok(None);
            }
            let mut parent = node.parent();
            let mut native = false;
            while let Some(p) = parent {
                if p.role() == accesskit::Role::Tree {
                    native = is_native_tree(p);
                    break;
                }
                parent = p.parent();
            }
            if !native {
                return Ok(None);
            }
            if node.is_disabled() {
                return Err(element_not_enabled());
            }
            Ok(Some((
                context.action_handler.clone(),
                TreeSelectionRequest {
                    node: node.locate().0,
                    action,
                },
            )))
        })?;
        if let Some((handler, intent)) = intent {
            handler.tree_selection(intent);
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
