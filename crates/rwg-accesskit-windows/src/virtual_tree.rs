//! Bounded virtual-tree discovery. Proxies belong to UIA callers, not the cache.

#![allow(non_upper_case_globals)]

use crate::{context::Context, node::PlatformNode_Impl, util::*};
use accesskit_consumer::{FullNodeId, NodeRef};
use std::sync::{Arc, Weak};
use windows::{
    Win32::{
        System::{Com::*, Variant::*},
        UI::Accessibility::*,
    },
    core::*,
};

fn variant_text(value: &VARIANT) -> Result<String> {
    // SAFETY: Read the union's BSTR only after checking its variant tag.
    unsafe {
        if value.Anonymous.Anonymous.vt != VT_BSTR {
            return Err(invalid_arg());
        }
        Ok(value.Anonymous.Anonymous.Anonymous.bstrVal.to_string())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TreeAction {
    Publish,
    Realize,
    Focus,
    Select,
    Add,
    Remove,
    Expand,
    Collapse,
}
#[derive(Clone, Debug)]
pub struct TreeRequest {
    pub root: accesskit::NodeId,
    pub binding: u64,
    pub parent: Option<u64>,
    pub generation: u64,
    pub index: u64,
    pub item: Option<u64>,
    pub action: TreeAction,
}

#[derive(Clone, Debug)]
struct Item {
    binding: u64,
    id: u64,
    parent: Option<u64>,
    generation: u64,
    index: u64,
    child_generation: u64,
    count: Option<u64>,
    realized: bool,
}
fn item(node: NodeRef<'_>) -> Option<Item> {
    let mut parts = node
        .class_name()?
        .strip_prefix("rwg.tree-item:")?
        .split(':');
    Some(Item {
        binding: parts.next()?.parse().ok()?,
        id: parts.next()?.parse().ok()?,
        parent: match parts.next()? {
            "root" => None,
            s => Some(s.parse().ok()?),
        },
        generation: parts.next()?.parse().ok()?,
        index: parts.next()?.parse().ok()?,
        child_generation: parts.next()?.parse().ok()?,
        count: parts.next()?.parse().ok(),
        realized: parts.next()? == "1",
    })
}
fn root(mut node: NodeRef<'_>) -> Option<NodeRef<'_>> {
    loop {
        if node
            .class_name()
            .is_some_and(|s| s.starts_with("rwg.virtual-tree:"))
        {
            return Some(node);
        }
        node = node.parent()?;
    }
}
fn root_metadata(node: NodeRef<'_>) -> Option<(u64, u64, Option<u64>)> {
    let mut p = node
        .class_name()?
        .strip_prefix("rwg.virtual-tree:")?
        .split(':');
    Some((
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next()?.parse().ok(),
    ))
}
fn list(node: NodeRef<'_>) -> Option<(u64, Option<u64>, u64, Option<u64>)> {
    if let Some((binding, generation, count)) = root_metadata(node) {
        return Some((binding, None, generation, count));
    }
    let i = item(node)?;
    Some((i.binding, Some(i.id), i.child_generation, i.count))
}
pub(crate) fn supports_container(node: NodeRef<'_>) -> bool {
    list(node).is_some_and(|(_, _, _, n)| n.is_some())
}
pub(crate) fn is_virtual(node: NodeRef<'_>) -> bool {
    item(node).is_some_and(|i| !i.realized)
}
fn descendants(node: NodeRef<'_>) -> Vec<NodeRef<'_>> {
    let mut work: Vec<_> = node.children().collect();
    let mut result = Vec::new();
    while let Some(n) = work.pop() {
        if root_metadata(n).is_some() {
            continue;
        }
        work.extend(n.children());
        result.push(n);
    }
    result
}
fn by_id(node: NodeRef<'_>, id: u64) -> Option<NodeRef<'_>> {
    descendants(node)
        .into_iter()
        .find(|&n| item(n).is_some_and(|i| i.id == id))
}
fn valid(node: NodeRef<'_>, request: &TreeRequest) -> bool {
    if root_metadata(node).is_none_or(|(b, _, _)| b != request.binding) {
        return false;
    }
    let parent = match request.parent {
        None => Some(node),
        Some(id) => by_id(node, id),
    };
    parent
        .and_then(list)
        .is_some_and(|(_, _, generation, count)| {
            generation == request.generation && count.is_none_or(|n| request.index < n)
        })
}
fn matching<'a>(node: NodeRef<'a>, r: &TreeRequest) -> Option<NodeRef<'a>> {
    descendants(node).into_iter().find(|&n| {
        item(n).is_some_and(|i| {
            i.binding == r.binding
                && i.parent == r.parent
                && i.index == r.index
                && i.generation == r.generation
                && r.item.is_none_or(|id| id == i.id)
        })
    })
}
fn runtime_id(root: FullNodeId, binding: u64, id: u64) -> Vec<i32> {
    let raw: u128 = root.into();
    vec![
        UiaAppendRuntimeId as i32,
        0x52574752,
        (raw >> 96) as i32,
        (raw >> 64) as i32,
        (raw >> 32) as i32,
        raw as i32,
        (binding >> 32) as i32,
        binding as i32,
        (id >> 32) as i32,
        id as i32,
    ]
}
pub(crate) fn realized_runtime_id(node: NodeRef<'_>) -> Option<Vec<i32>> {
    let i = item(node)?;
    Some(runtime_id(root(node)?.id(), i.binding, i.id))
}

// Only UIA workers wait. No document/tree lock is held while invoking a host
// callback or sleeping; the window thread remains free to service its source.
fn wait(
    context: &Arc<Context>,
    root_id: FullNodeId,
    request: TreeRequest,
) -> Result<IRawElementProviderSimple> {
    let owner = unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(context.hwnd.0, None)
    };
    if owner == unsafe { windows::Win32::System::Threading::GetCurrentThreadId() } {
        context
            .action_handler
            .tree_error("cannot wait for asynchronous tree data from the window thread".into());
        return Err(Error::from_hresult(HRESULT(UIA_E_INVALIDOPERATION as i32)));
    }
    context.action_handler.tree_action(request.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let tick = *context.source_updates.0.lock().unwrap();
        {
            let tree = context.read_tree();
            let node = tree
                .state()
                .node_by_id(root_id)
                .filter(|&n| valid(n, &request))
                .ok_or_else(element_not_available)?;
            if let Some(peer) = matching(node, &request) {
                let ready = matches!(request.action, TreeAction::Publish)
                    || item(peer).is_some_and(|i| i.realized);
                if ready {
                    return Ok(context
                        .get_or_create_platform_node(peer.id())
                        .into_interface());
                }
            }
        }
        if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(context.hwnd.0)) }
            .as_bool()
        {
            return Err(element_not_available());
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            context
                .action_handler
                .tree_error("timed out obtaining a virtual tree item".into());
            return Err(Error::from_hresult(HRESULT(UIA_E_TIMEOUT as i32)));
        }
        let guard = context.source_updates.0.lock().unwrap();
        if *guard != tick {
            continue;
        }
        let _ = context
            .source_updates
            .1
            .wait_timeout(guard, remaining.min(std::time::Duration::from_millis(100)))
            .unwrap();
    }
}

impl PlatformNode_Impl {
    pub(crate) fn find_tree_item(
        &self,
        start: Ref<IRawElementProviderSimple>,
        property: UIA_PROPERTY_ID,
    ) -> Result<IRawElementProviderSimple> {
        if property.0 != 0 {
            return Err(not_implemented());
        }
        let after = if let Some(start) = start.as_ref() {
            let class = unsafe { start.GetPropertyValue(UIA_ClassNamePropertyId) }?;
            let class = variant_text(&class)?;
            let mut p = class
                .strip_prefix("rwg.tree-item:")
                .ok_or_else(invalid_arg)?
                .split(':');
            let binding = p
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(invalid_arg)?;
            let _ = p.next();
            let parent = p.next().ok_or_else(invalid_arg)?.to_string();
            let generation = p
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(invalid_arg)?;
            let index = p
                .next()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(invalid_arg)?;
            Some((binding, parent, generation, index))
        } else {
            None
        };
        let (context, root_id, request) = self.resolve_with_context(|node, context| {
            if !context.action_handler.supports_tree_actions() {
                return Err(not_implemented());
            }
            let (binding, parent, generation, count) = list(node).ok_or_else(invalid_arg)?;
            let index = if let Some((b, p, g, index)) = &after {
                let expected = parent.map_or_else(|| "root".into(), |id| id.to_string());
                if *b != binding || *g != generation || *p != expected {
                    return Err(element_not_available());
                }
                index.saturating_add(1)
            } else {
                0
            };
            if count.is_some_and(|n| index >= n) {
                return Err(Error::empty());
            }
            let root = root(node).ok_or_else(element_not_available)?;
            Ok((
                context.clone(),
                root.id(),
                TreeRequest {
                    root: root.locate().0,
                    binding,
                    parent,
                    generation,
                    index,
                    item: None,
                    action: TreeAction::Publish,
                },
            ))
        })?;
        let peer = wait(&context, root_id, request.clone())?;
        let class = variant_text(&unsafe { peer.GetPropertyValue(UIA_ClassNamePropertyId) }?)?;
        let label = variant_text(&unsafe { peer.GetPropertyValue(UIA_NamePropertyId) }?)?;
        let id = class
            .split(':')
            .nth(2)
            .and_then(|s| s.parse().ok())
            .ok_or_else(element_not_available)?;
        Ok(VirtualItem {
            context: Arc::downgrade(&context),
            root: root_id,
            request: TreeRequest {
                item: Some(id),
                ..request
            },
            class,
            label,
        }
        .into_object()
        .into_interface())
    }
}

pub(crate) fn virtual_pattern(node: &PlatformNode_Impl) -> Result<IUnknown> {
    let proxy = node.resolve_with_context(|n, c| {
        let i = item(n).ok_or_else(element_not_available)?;
        let root = root(n).ok_or_else(element_not_available)?;
        Ok(VirtualItem {
            context: Arc::downgrade(c),
            root: root.id(),
            request: TreeRequest {
                root: root.locate().0,
                binding: i.binding,
                parent: i.parent,
                generation: i.generation,
                index: i.index,
                item: Some(i.id),
                action: TreeAction::Realize,
            },
            class: n.class_name().unwrap_or_default().into(),
            label: n.data().label().unwrap_or_default().into(),
        }
        .into_object())
    })?;
    proxy.into_interface::<IVirtualizedItemProvider>().cast()
}

#[implement(
    IRawElementProviderSimple,
    IRawElementProviderFragment,
    IVirtualizedItemProvider
)]
struct VirtualItem {
    context: Weak<Context>,
    root: FullNodeId,
    request: TreeRequest,
    class: String,
    label: String,
}
impl VirtualItem_Impl {
    fn resolve<T>(&self, f: impl FnOnce(NodeRef<'_>, &Arc<Context>) -> Result<T>) -> Result<T> {
        let context = self.context.upgrade().ok_or_else(element_not_available)?;
        let tree = context.read_tree();
        let root = tree
            .state()
            .node_by_id(self.root)
            .filter(|&n| valid(n, &self.request))
            .ok_or_else(element_not_available)?;
        f(root, &context)
    }
    fn realized(&self) -> Result<IRawElementProviderSimple> {
        self.resolve(|root, context| {
            let peer = matching(root, &self.request)
                .filter(|&n| item(n).is_some_and(|i| i.realized))
                .ok_or_else(element_not_available)?;
            Ok(context
                .get_or_create_platform_node(peer.id())
                .into_interface())
        })
    }
}
#[allow(non_snake_case)]
impl IRawElementProviderSimple_Impl for VirtualItem_Impl {
    fn ProviderOptions(&self) -> Result<ProviderOptions> {
        Ok(ProviderOptions_ServerSideProvider)
    }
    fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
        Err(Error::empty())
    }
    fn GetPatternProvider(&self, id: UIA_PATTERN_ID) -> Result<IUnknown> {
        self.resolve(|_, _| Ok(()))?;
        if id == UIA_VirtualizedItemPatternId {
            return self.to_interface::<IVirtualizedItemProvider>().cast();
        }
        unsafe { self.realized()?.GetPatternProvider(id) }
    }
    fn GetPropertyValue(&self, id: UIA_PROPERTY_ID) -> Result<VARIANT> {
        if let Ok(peer) = self.realized() {
            return unsafe { peer.GetPropertyValue(id) };
        }
        self.resolve(|_, _| Ok(()))?;
        Ok(match id {
            UIA_ControlTypePropertyId => UIA_TreeItemControlTypeId.0.into(),
            UIA_NamePropertyId => self.label.as_str().into(),
            UIA_ClassNamePropertyId => self.class.as_str().into(),
            UIA_IsOffscreenPropertyId | UIA_IsVirtualizedItemPatternAvailablePropertyId => {
                true.into()
            }
            _ => return Err(element_not_available()),
        })
    }
}
#[allow(non_snake_case)]
impl IVirtualizedItemProvider_Impl for VirtualItem_Impl {
    fn Realize(&self) -> Result<()> {
        if self.realized().is_ok() {
            return Ok(());
        }
        let context = self.context.upgrade().ok_or_else(element_not_available)?;
        wait(
            &context,
            self.root,
            TreeRequest {
                action: TreeAction::Realize,
                ..self.request.clone()
            },
        )
        .map(|_| ())
    }
}
#[allow(non_snake_case)]
impl IRawElementProviderFragment_Impl for VirtualItem_Impl {
    fn Navigate(&self, direction: NavigateDirection) -> Result<IRawElementProviderFragment> {
        if let Ok(peer) = self.realized() {
            let fragment: IRawElementProviderFragment = peer.cast()?;
            return unsafe { fragment.Navigate(direction) };
        }
        if direction != NavigateDirection_Parent {
            return Err(Error::empty());
        }
        self.resolve(|root, context| {
            let parent = self
                .request
                .parent
                .and_then(|id| by_id(root, id))
                .unwrap_or(root);
            Ok(context
                .get_or_create_platform_node(parent.id())
                .into_interface())
        })
    }
    fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
        self.resolve(|_, _| Ok(()))?;
        Ok(safe_array_from_i32_slice(&runtime_id(
            self.root,
            self.request.binding,
            self.request.item.unwrap(),
        )))
    }
    fn BoundingRectangle(&self) -> Result<UiaRect> {
        let p: IRawElementProviderFragment = self.realized()?.cast()?;
        unsafe { p.BoundingRectangle() }
    }
    fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
        Ok(std::ptr::null_mut())
    }
    fn SetFocus(&self) -> Result<()> {
        let handler = self.resolve(|_, c| Ok(c.action_handler.clone()))?;
        handler.tree_action(TreeRequest {
            action: TreeAction::Focus,
            ..self.request.clone()
        });
        Ok(())
    }
    fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
        self.resolve(|mut root, c| {
            while let Some(p) = root.parent() {
                root = p;
            }
            Ok(c.get_or_create_platform_node(root.id()).into_interface())
        })
    }
}
