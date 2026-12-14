//! Native authored ul/li trees. `vtree` adds asynchronous child sources.

use rwg_value::names::ident;
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use rwg_dom::{Dom, NodeId, NodeKind};
use rwg_geom::Rect;

use crate::behavior::{BehaviorCtx, BehaviorFrameCtx};
use crate::events::{Modifiers, MouseButton};

#[cfg(feature = "vtree")]
pub mod source;
use crate::{Behavior, DocInner, Document, Event, EventKind, NamedKey};
pub(crate) mod presentation;

static NEXT_BINDING: AtomicU64 = AtomicU64::new(1);

impl State {
    fn is_selected(&self, key: &Key) -> bool {
        #[cfg(feature = "vtree")]
        if let (Some(source), Key::Source(id)) = (&self.source, key) {
            return source.selected(*id, &self.selected);
        }
        self.selected.contains(key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    Authored(Arc<str>),
    Dom(NodeId),
    #[cfg(feature = "vtree")]
    Source(source::ItemId),
}

#[derive(Clone)]
pub(crate) struct Row {
    pub node: NodeId,
    pub key: Key,
    pub parent: Option<NodeId>,
    pub shown: bool,
    pub expanded: bool,
    pub caption: String,
}

pub(crate) struct State {
    pub binding: u64,
    pub rows: Vec<Row>,
    pub selected: HashSet<Key>,
    pub active: Option<Key>,
    pub anchor: Option<Key>,
    pub epoch: u64,
    errors: HashSet<String>,
    typed: String,
    typed_at: f64,
    pub(crate) visuals: HashMap<NodeId, presentation::Visual>,
    pub(crate) hovered: Option<(NodeId, presentation::Part)>,
    pub(crate) pressed: Option<(NodeId, Key)>,
    pub(crate) consumed_click: bool,
    pub(crate) presentation_style: Option<std::rc::Rc<rwg_css::properties::ComputedStyle>>,
    #[cfg(feature = "vtree")]
    pub source: Option<Box<source::State>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            binding: NEXT_BINDING.fetch_add(1, Ordering::Relaxed),
            rows: Vec::new(),
            selected: HashSet::new(),
            active: None,
            anchor: None,
            epoch: 0,
            errors: HashSet::new(),
            typed: String::new(),
            typed_at: 0.0,
            visuals: HashMap::new(),
            hovered: None,
            pressed: None,
            consumed_click: false,
            presentation_style: None,
            #[cfg(feature = "vtree")]
            source: None,
        }
    }
}

/// A control instance, invalidated by removal, reload or behavior replacement.
#[derive(Clone, Copy, Debug)]
pub struct TreeHandle {
    pub(crate) node: NodeId,
    pub(crate) binding: u64,
}

pub(crate) fn error(d: &DocInner, message: impl Into<String>) {
    d.diagnostics.emit(rwg_diagnostics::Diagnostic::new(
        rwg_diagnostics::DiagnosticLevel::Error,
        "engine.tree",
        message,
    ));
}

pub(crate) fn diagnosed<T>(doc: &Document, result: Result<T, String>) -> Result<T, String> {
    if let Err(message) = &result {
        error(&doc.inner.borrow(), message.clone());
    }
    result
}

fn is(dom: &Dom, n: NodeId, name: &str) -> bool {
    dom.get(n)
        .and_then(|n| n.as_element())
        .is_some_and(|e| e.name == name)
}

/// The caption excludes child groups, nested trees and inert/editor content.
pub(crate) fn caption(d: &DocInner, item: NodeId) -> String {
    let dom = &d.dom;
    if let Some(ids) = dom.get_attribute(item, ident::ARIA_LABELLEDBY) {
        let label = ids
            .split_ascii_whitespace()
            .filter_map(|id| dom.element_by_id(id))
            .map(|n| dom.text_content(n))
            .collect::<Vec<_>>()
            .join(" ");
        if !label.trim().is_empty() {
            return label.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    if let Some(label) = dom.get_attribute(item, ident::ARIA_LABEL) {
        return label.trim().to_string();
    }
    if let Some(label) = owned_role(d, item, ident::LABEL) {
        return dom
            .text_content(label)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    }
    let mut text = String::new();
    let mut stack: Vec<_> = dom.children_rev(item).collect();
    while let Some(n) = stack.pop() {
        match &dom.node(n).kind {
            NodeKind::Element(e) if e.attr(ident::ARIA_HIDDEN) == Some(ident::TRUE) => {}
            NodeKind::Text(s) => text.push_str(s),
            NodeKind::Element(e) if e.name == ident::IMG => {
                text.push(' ');
                text.push_str(e.attr(ident::ALT).unwrap_or(""));
                text.push(' ');
            }
            NodeKind::Element(e)
                if !matches!(
                    &*e.name,
                    ident::UL
                        | ident::TEMPLATE
                        | ident::INPUT
                        | ident::TEXTAREA
                        | ident::SCRIPT
                        | ident::STYLE
                ) =>
            {
                stack.extend(dom.children_rev(n));
            }
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr(d: &mut DocInner, n: NodeId, name: &str, value: &str) {
    if d.dom.get_attribute(n, name) != Some(value) {
        d.el_set_attr(n, name, value);
    }
}

pub(crate) fn refresh(d: &mut DocInner, root: NodeId) {
    #[cfg(feature = "vtree")]
    if source::refresh_rows(d, root) {
        return;
    }
    let Some(mut state) = d.trees.remove(&root) else {
        return;
    };
    let old: HashMap<_, _> = state
        .rows
        .iter()
        .map(|r| (r.key.clone(), r.clone()))
        .collect();
    let mut rows = Vec::new();
    let mut errors = HashSet::new();
    let mut seen = HashSet::new();
    let mut stack = vec![(root, None, 1u32, true)];
    #[cfg(feature = "a11y")]
    attr(d, root, ident::ROLE, ident::TREE);
    if d.dom.get_attribute(root, ident::TABINDEX).is_none() {
        attr(d, root, ident::TABINDEX, "0");
    }
    let multiple = d.dom.get_attribute(root, ident::SELECTION) == Some(ident::MULTIPLE);
    if !matches!(
        d.dom.get_attribute(root, ident::SELECTION),
        None | Some("single" | ident::MULTIPLE | ident::NONE)
    ) {
        errors.insert("selection must be single, multiple or none".into());
    }
    #[cfg(feature = "a11y")]
    attr(
        d,
        root,
        ident::ARIA_MULTISELECTABLE,
        if multiple { ident::TRUE } else { ident::FALSE },
    );
    while let Some((group, parent, depth, parent_shown)) = stack.pop() {
        let parent_shown = parent_shown
            && d.styles
                .get(&group)
                .is_none_or(|s| s.display != rwg_css::properties::Display::None);
        if group != root {
            #[cfg(feature = "a11y")]
            attr(d, group, ident::ROLE, ident::GROUP);
            attr(d, group, ident::TREE_GROUP, "");
        }
        let kids: Vec<_> = d
            .dom
            .children(group)
            .filter(|&n| is(&d.dom, n, ident::LI))
            .collect();
        #[cfg(feature = "a11y")]
        let count = kids.len();
        let mut descendants = Vec::new();
        for (_index, node) in kids.into_iter().enumerate() {
            let key = d
                .dom
                .get_attribute(node, ident::KEY)
                .map_or(Key::Dom(node), |s| Key::Authored(Arc::from(s)));
            if !seen.insert(key.clone()) {
                errors.insert(format!("duplicate tree key: {key:?}"));
                continue;
            }
            let previous = old.get(&key);
            if let Some(previous) = previous.filter(|r| r.node != node && r.expanded)
                && d.dom.get_attribute(node, ident::EXPANDED).is_none()
            {
                let _ = previous;
                attr(d, node, ident::EXPANDED, "");
            }
            let child_group = d.dom.tree_group(node);
            if d.dom
                .children(node)
                .filter(|&n| is(&d.dom, n, ident::UL) && !d.dom.is_tree_root(n))
                .count()
                > 1
            {
                errors.insert("a tree item may have only one direct child group".into());
            }
            let expanded = d.dom.get_attribute(node, ident::EXPANDED).is_some();
            let shown = parent_shown
                && d.styles
                    .get(&node)
                    .is_none_or(|s| s.display != rwg_css::properties::Display::None);
            let text = caption(d, node);
            if previous.is_none() && d.dom.get_attribute(node, ident::SELECTED).is_some() {
                state.selected.insert(key.clone());
            }
            attr(d, node, ident::TREE_ITEM, "");
            #[cfg(feature = "a11y")]
            {
                attr(d, node, ident::ROLE, ident::TREEITEM);
                attr(d, node, ident::ARIA_LEVEL, &depth.to_string());
                attr(d, node, ident::ARIA_POSINSET, &(_index + 1).to_string());
                attr(d, node, ident::ARIA_SETSIZE, &count.to_string());
            }
            if child_group.is_some() {
                attr(
                    d,
                    node,
                    ident::ARIA_EXPANDED,
                    if expanded { ident::TRUE } else { ident::FALSE },
                );
            } else if d.dom.get_attribute(node, ident::ARIA_EXPANDED).is_some() {
                d.el_remove_attr(node, ident::ARIA_EXPANDED);
            }
            rows.push(Row {
                node,
                key,
                parent,
                shown,
                expanded,
                caption: text,
            });
            if let Some(child_group) = child_group {
                descendants.push((
                    child_group,
                    Some(node),
                    depth.saturating_add(1),
                    shown && expanded,
                ));
            }
        }
        // Insert each group's descendants before its next sibling during the final preorder sort.
        stack.extend(descendants.into_iter().rev());
    }
    let positions: HashMap<_, _> = d
        .dom
        .descendants(root)
        .into_iter()
        .enumerate()
        .map(|(i, n)| (n, i))
        .collect();
    rows.sort_by_key(|r| positions.get(&r.node).copied().unwrap_or(usize::MAX));
    state.selected.retain(|key| seen.contains(key));
    if d.dom.get_attribute(root, ident::SELECTION) == Some(ident::NONE) {
        state.selected.clear();
    }
    if !multiple && state.selected.len() > 1 {
        let keep = rows
            .iter()
            .find(|r| state.is_selected(&r.key))
            .map(|r| r.key.clone());
        state.selected.retain(|key| Some(key) == keep.as_ref());
    }
    if let Some(key) = &state.active
        && !rows.iter().any(|r| &r.key == key && r.shown)
    {
        let mut parent = old.get(key).and_then(|r| r.parent);
        state.active = None;
        while let Some(node) = parent {
            if let Some(row) = rows.iter().find(|r| r.node == node && r.shown) {
                state.active = Some(row.key.clone());
                break;
            }
            parent = state
                .rows
                .iter()
                .find(|r| r.node == node)
                .and_then(|r| r.parent);
        }
    }
    if state.active.is_none() {
        state.active = rows.iter().find(|r| r.shown).map(|r| r.key.clone());
    }
    for row in &rows {
        attr(
            d,
            row.node,
            ident::ARIA_SELECTED,
            if state.is_selected(&row.key) {
                ident::TRUE
            } else {
                ident::FALSE
            },
        );
        d.el_set_state(
            row.node,
            rwg_dom::StateKind::Current,
            state.active.as_ref() == Some(&row.key),
        );
    }
    #[cfg(feature = "a11y")]
    {
        if let Some(row) = rows.iter().find(|r| state.active.as_ref() == Some(&r.key)) {
            let id = d
                .dom
                .get_attribute(row.node, ident::ID)
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!("rwg-tree-{}-{}", state.binding, rwg_dom::node_key(row.node))
                });
            attr(d, row.node, ident::ID, &id);
            attr(d, root, ident::ARIA_ACTIVEDESCENDANT, &id);
        } else if d
            .dom
            .get_attribute(root, ident::ARIA_ACTIVEDESCENDANT)
            .is_some()
        {
            d.el_remove_attr(root, ident::ARIA_ACTIVEDESCENDANT);
        }
    }
    for message in errors.difference(&state.errors) {
        error(d, message.clone());
    }
    state.errors = errors;
    state.rows = rows;
    d.trees.insert(root, state);
}

fn owned_item(d: &DocInner, root: NodeId, target: NodeId) -> Option<NodeId> {
    let mut item = None;
    for n in std::iter::once(target).chain(d.dom.ancestors(target)) {
        if n == root {
            return item;
        }
        if d.dom.is_tree_root(n) || crate::events::is_interactive(&d.dom, n) {
            return None;
        }
        if is(&d.dom, n, ident::LI) && item.is_none() {
            item = Some(n);
        }
    }
    None
}

#[derive(Default)]
pub(crate) struct NativeTree {
    stamp: Option<(u64, u64, u64, u64)>,
}

impl Behavior for NativeTree {
    fn script_methods(&self) -> &'static [&'static str] {
        &["getItemText", "setItemText"]
    }
    fn invoke(
        &mut self,
        root: NodeId,
        method: &str,
        args: &[rwg_value::Value],
        ctx: &mut BehaviorCtx<'_>,
    ) -> Option<Result<rwg_value::Value, String>> {
        if !matches!(method, "getItemText" | "setItemText") {
            return None;
        }
        let result = (|| {
            let key = args.first().ok_or("item key is required")?.to_string();
            let tree = ctx.d.trees.get(&root).ok_or("tree is not attached")?;
            let item = tree
                .rows
                .iter()
                .find(|r| {
                    ctx.dom().get_attribute(r.node, ident::KEY) == Some(&key)
                        || ctx.dom().get_attribute(r.node, ident::ID) == Some(&key)
                        || ctx.dom().get_attribute(r.node, ident::TREE_SOURCE_ID) == Some(&key)
                })
                .map(|r| r.node)
                .ok_or("item is not realized in this tree")?;
            if method == "getItemText" {
                return text_target(ctx.d, item).map(|target| {
                    rwg_value::Value::string(if target == item {
                        own_text(&ctx.d.dom, item)
                    } else {
                        ctx.d.dom.text_content(target)
                    })
                });
            }
            let value = args.get(1).ok_or("item text is required")?.to_string();
            let target = text_target(ctx.d, item)?;
            #[cfg(feature = "vtree")]
            if ctx
                .dom()
                .get_attribute(item, ident::TREE_SOURCE_ID)
                .is_some()
            {
                let h = TreeHandle {
                    node: root,
                    binding: tree.binding,
                };
                ctx.post(move |doc| {
                    let _ = h.set_item_text(doc, item, &value);
                });
                return Ok(rwg_value::Value::Undefined);
            }
            write_owned_text(ctx.d, item, target, &value)?;
            Ok(rwg_value::Value::Undefined)
        })();
        if let Err(message) = &result {
            error(ctx.d, message.clone());
        }
        Some(result)
    }
    fn attached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        if ctx.dom().is_tree_root(node) {
            ctx.d.trees.entry(node).or_default();
        }
    }
    fn detached(&mut self, node: NodeId, ctx: &mut BehaviorCtx<'_>) {
        ctx.d.trees.remove(&node);
    }
    fn wants_event(&self, ty: &crate::EventType) -> bool {
        matches!(
            ty.kind(),
            Some(
                EventKind::Click
                    | EventKind::KeyDown
                    | EventKind::MouseDown
                    | EventKind::MouseUp
                    | EventKind::LostPointerCapture
            )
        )
    }
    fn on_event(&mut self, root: NodeId, event: &mut Event, ctx: &mut BehaviorCtx<'_>) {
        if !ctx.d.trees.contains_key(&root) || ctx.dom().is_disabled(root) {
            return;
        }
        #[cfg(feature = "vtree")]
        if event.is(EventKind::KeyDown) && source::edit_key(root, event, ctx) {
            return;
        }
        if presentation::input(root, event, ctx) {
            return;
        }
        if event.target == root
            && let Some(key) = event.key()
        {
            let mods = key.mods;
            let named = key.key.named();
            let text = key.key.ch();
            if named.is_some_and(|n| {
                matches!(
                    n,
                    NamedKey::ArrowUp
                        | NamedKey::ArrowDown
                        | NamedKey::ArrowLeft
                        | NamedKey::ArrowRight
                        | NamedKey::Home
                        | NamedKey::End
                        | NamedKey::PageUp
                        | NamedKey::PageDown
                        | NamedKey::Enter
                )
            }) || text == Some(' ')
            {
                event.prevent_default();
                ctx.post(move |doc| doc.tree_key(root, named, text, mods));
            } else if text.is_some_and(|c| !c.is_control()) && !mods.ctrl && !mods.meta && !mods.alt
            {
                ctx.post_default_action(move |doc| doc.tree_key(root, None, text, mods));
            }
        }
    }
    fn on_frame(&mut self, ctx: &mut BehaviorFrameCtx<'_>) {
        let root = ctx.node;
        let Some(state) = ctx.d.trees.get(&root) else {
            return;
        };
        let stamp = (
            ctx.dom().layout_inputs_epoch(),
            ctx.dom().structure_epoch(),
            state.epoch,
            ctx.d.tree_layout_epoch,
        );
        if self.stamp != Some(stamp) {
            refresh(ctx.d, root);
            ctx.request_paint_subtree();
            self.stamp = Some(stamp);
        }
        presentation::frame(ctx);
        #[cfg(feature = "vtree")]
        if ctx.d.trees.get(&root).is_some_and(|s| s.source.is_some()) {
            ctx.post(move |doc| doc.measure_native_tree(root));
        }
    }
}

pub(crate) fn paint_underlay(
    canvas: &mut dyn rwg_gfx::Canvas,
    dom: &Dom,
    trees: &rwg_dom::NodeMap<State>,
    node: NodeId,
    images: Option<rwg_paint::ImageOf<'_>>,
) {
    if let Some(root) = dom.tree_root(node)
        && let Some(tree) = trees.get(&root)
        && let Some(v) = tree.visuals.get(&node)
    {
        v.paint_underlay(canvas, images);
    }
}

pub(crate) fn paint_overlay(
    canvas: &mut dyn rwg_gfx::Canvas,
    dom: &Dom,
    trees: &rwg_dom::NodeMap<State>,
    node: NodeId,
) {
    if let Some(root) = dom.tree_root(node)
        && let Some(tree) = trees.get(&root)
        && let Some(v) = tree.visuals.get(&node)
    {
        v.paint_overlay(canvas);
    }
}

impl Document {
    /// Obtain the attached authored or virtual tree instance after its first pump.
    pub fn tree_handle(&self, node: NodeId) -> Option<TreeHandle> {
        self.inner.borrow().trees.get(&node).map(|s| TreeHandle {
            node,
            binding: s.binding,
        })
    }

    fn tree_select(
        &mut self,
        root: NodeId,
        item: NodeId,
        mods: Modifiers,
        focus_only: bool,
    ) -> Result<(), String> {
        let result = (|| {
            let mut d = self.inner.borrow_mut();
            refresh(&mut d, root);
            let multiple = d.dom.get_attribute(root, ident::SELECTION) == Some(ident::MULTIPLE);
            let selectable = d.dom.get_attribute(root, ident::SELECTION) != Some(ident::NONE);
            let state = d.trees.get_mut(&root).ok_or("tree is not attached")?;
            #[cfg(feature = "vtree")]
            if let Some(source) = state.source.as_mut() {
                source.cancel_navigation();
            }
            let row = state
                .rows
                .iter()
                .find(|r| r.node == item && r.shown)
                .ok_or("tree item is not visible")?;
            let key = row.key.clone();
            if selectable && !focus_only {
                #[cfg(feature = "vtree")]
                let virtual_range = if multiple && mods.shift {
                    state
                        .source
                        .as_ref()
                        .map(|s| s.range_keys(state.anchor.as_ref(), &key))
                        .transpose()?
                } else {
                    None
                };
                #[cfg(feature = "vtree")]
                let handled_range = virtual_range.is_some();
                #[cfg(not(feature = "vtree"))]
                let handled_range = false;
                #[cfg(feature = "vtree")]
                if let Some((ids, ranges)) = virtual_range {
                    let source = state.source.as_mut().unwrap();
                    if !mods.ctrl && !mods.meta {
                        state.selected.clear();
                        source.ranges = Arc::from([]);
                        source.excluded.clear();
                    }
                    if source.ranges.len() + ranges.len() > 64 {
                        return Err("selection exceeds 64 source ranges".into());
                    }
                    source.ranges = source
                        .ranges
                        .iter()
                        .cloned()
                        .chain(ranges)
                        .collect::<Vec<_>>()
                        .into();
                    state.selected.extend(ids);
                }
                if multiple && mods.shift && !handled_range {
                    let visible: Vec<_> = state
                        .rows
                        .iter()
                        .filter(|r| r.shown)
                        .map(|r| r.key.clone())
                        .collect();
                    let a = state
                        .anchor
                        .as_ref()
                        .and_then(|k| visible.iter().position(|v| v == k))
                        .unwrap_or(0);
                    let b = visible.iter().position(|k| k == &key).unwrap();
                    if !mods.ctrl && !mods.meta {
                        state.selected.clear();
                    }
                    state
                        .selected
                        .extend(visible[a.min(b)..=a.max(b)].iter().cloned());
                } else if !handled_range && multiple && (mods.ctrl || mods.meta) {
                    #[cfg(feature = "vtree")]
                    let was_selected = state.is_selected(&key);
                    if !state.selected.remove(&key) {
                        state.selected.insert(key.clone());
                    }
                    #[cfg(feature = "vtree")]
                    if let (Some(source), Key::Source(id)) = (&mut state.source, &key) {
                        if was_selected {
                            state.selected.remove(&key);
                            source.excluded.insert(*id);
                        } else {
                            source.excluded.remove(id);
                        }
                    }
                    state.anchor = Some(key.clone());
                } else if !handled_range {
                    #[cfg(feature = "vtree")]
                    if let Some(source) = state.source.as_mut() {
                        source.ranges = Arc::from([]);
                        source.excluded.clear();
                    }
                    state.selected.clear();
                    state.selected.insert(key.clone());
                    state.anchor = Some(key.clone());
                }
            }
            state.active = Some(key);
            state.epoch = state.epoch.wrapping_add(1);
            d.dirty_flag.set(true);
            refresh(&mut d, root);
            Ok(())
        })();
        diagnosed(self, result)?;
        self.scroll_into_view(item);
        if !focus_only {
            self.dispatch_event(Event::new(EventKind::Change, root).not_cancelable());
        }
        Ok(())
    }

    fn tree_set_expanded(
        &mut self,
        root: NodeId,
        item: NodeId,
        expanded: bool,
    ) -> Result<(), String> {
        #[cfg(feature = "vtree")]
        let source_id = self
            .dom()
            .get_attribute(item, ident::TREE_SOURCE_ID)
            .and_then(|s| s.parse::<u64>().ok());
        #[cfg(feature = "vtree")]
        if let Some(id) = source_id {
            let handle = self
                .tree_handle(root)
                .ok_or_else(|| "tree is not attached".to_string())?;
            return handle.set_item_expanded(self, source::ItemId(id), expanded);
        }
        let result = (|| {
            let d = self.inner.borrow();
            if d.dom.tree_root(item) != Some(root) || d.dom.tree_group(item).is_none() {
                return Err("item has no child group in this tree".into());
            }
            if !expanded
                && d.composition_origin
                    .is_some_and(|n| d.dom.ancestors(n).any(|p| p == item))
            {
                return Err("finish native composition before collapsing its ancestor".into());
            }
            Ok(())
        })();
        diagnosed(self, result)?;
        let was = self.dom().get_attribute(item, ident::EXPANDED).is_some();
        if was == expanded {
            return Ok(());
        }
        let focused = self
            .focused()
            .filter(|&n| self.dom().ancestors(n).any(|p| p == item));
        if expanded {
            self.set_attribute(item, ident::EXPANDED, "");
        } else {
            self.remove_attribute(item, ident::EXPANDED);
        }
        refresh(&mut self.inner.borrow_mut(), root);
        if !expanded && focused.is_some() {
            self.set_focus(Some(root), true);
        }
        self.dispatch_event(
            Event::new(
                crate::EventType::parse(if expanded { "expand" } else { "collapse" }),
                item,
            )
            .not_cancelable(),
        );
        Ok(())
    }

    fn tree_key(
        &mut self,
        root: NodeId,
        named: Option<NamedKey>,
        text: Option<char>,
        mods: Modifiers,
    ) {
        #[cfg(feature = "vtree")]
        if source::virtual_key(self, root, named, text, mods) {
            return;
        }
        let mut d = self.inner.borrow_mut();
        refresh(&mut d, root);
        let Some(state) = d.trees.get(&root) else {
            return;
        };
        let visible: Vec<_> = state
            .rows
            .iter()
            .filter(|r| r.shown && !d.dom.is_disabled(r.node))
            .cloned()
            .collect();
        if visible.is_empty() {
            return;
        }
        let current = visible
            .iter()
            .position(|r| state.active.as_ref() == Some(&r.key))
            .unwrap_or(0);
        let active = visible[current].clone();
        let rtl = d
            .styles
            .get(&root)
            .is_some_and(|s| s.direction == rwg_css::properties::Direction::Rtl);
        let expand = if rtl {
            NamedKey::ArrowLeft
        } else {
            NamedKey::ArrowRight
        };
        let collapse = if rtl {
            NamedKey::ArrowRight
        } else {
            NamedKey::ArrowLeft
        };
        let page = d
            .layout
            .get(root)
            .map_or(10, |b| (b.content_box.h / 22.0).max(1.0) as usize);
        let mut target = None;
        let mut toggle = None;
        let mut activate = false;
        match named {
            Some(NamedKey::ArrowUp) => target = Some(current.saturating_sub(1)),
            Some(NamedKey::ArrowDown) => target = Some((current + 1).min(visible.len() - 1)),
            Some(NamedKey::Home) => target = Some(0),
            Some(NamedKey::End) => target = Some(visible.len() - 1),
            Some(NamedKey::PageUp) => target = Some(current.saturating_sub(page)),
            Some(NamedKey::PageDown) => {
                target = Some(current.saturating_add(page).min(visible.len() - 1))
            }
            Some(n) if n == expand => {
                if d.dom
                    .get_attribute(active.node, ident::ARIA_EXPANDED)
                    .is_some()
                    && !active.expanded
                {
                    toggle = Some(true);
                } else {
                    target = visible.iter().position(|r| r.parent == Some(active.node));
                }
            }
            Some(n) if n == collapse => {
                if d.dom
                    .get_attribute(active.node, ident::ARIA_EXPANDED)
                    .is_some()
                    && active.expanded
                {
                    toggle = Some(false);
                } else {
                    target = active
                        .parent
                        .and_then(|p| visible.iter().position(|r| r.node == p));
                }
            }
            Some(NamedKey::Enter) => activate = true,
            _ if text == Some(' ') => target = Some(current),
            _ if mods.ctrl || mods.meta => {}
            _ if text.is_some() => {
                let now = d.animations.now;
                let state = d.trees.get_mut(&root).unwrap();
                if now - state.typed_at > 1000.0 {
                    state.typed.clear();
                }
                state.typed_at = now;
                state.typed.extend(text.unwrap().to_lowercase());
                target = (1..=visible.len())
                    .map(|i| (current + i) % visible.len())
                    .find(|&i| visible[i].caption.to_lowercase().starts_with(&state.typed));
            }
            _ => {}
        }
        drop(d);
        if let Some(expanded) = toggle {
            let _ = self.tree_set_expanded(root, active.node, expanded);
        }
        if let Some(index) = target {
            let focus_only = (mods.ctrl || mods.meta) && !mods.shift && text != Some(' ');
            let _ = self.tree_select(root, visible[index].node, mods, focus_only);
        }
        if activate {
            self.dispatch_event(Event::new(EventKind::Activate, active.node));
        }
    }

    #[cfg(feature = "a11y")]
    pub(crate) fn tree_accessibility_selection(
        &mut self,
        node: NodeId,
        additive: Option<bool>,
    ) -> bool {
        let Some(root) = self.dom().tree_root(node) else {
            return false;
        };
        let mut d = self.inner.borrow_mut();
        if d.dom.is_disabled(node)
            || d.dom.get_attribute(root, ident::SELECTION) == Some(ident::NONE)
        {
            return false;
        }
        refresh(&mut d, root);
        let multiple = d.dom.get_attribute(root, ident::SELECTION) == Some(ident::MULTIPLE);
        let Some(tree) = d.trees.get_mut(&root) else {
            return false;
        };
        let Some(key) = tree
            .rows
            .iter()
            .find(|r| r.node == node && r.shown)
            .map(|r| r.key.clone())
        else {
            return false;
        };
        if additive == Some(false) {
            tree.selected.remove(&key);
        } else {
            if additive.is_none() || !multiple {
                tree.selected.clear();
            }
            tree.selected.insert(key.clone());
        }
        if additive.is_none() {
            tree.active = Some(key);
        }
        tree.epoch = tree.epoch.wrapping_add(1);
        d.dirty_flag.set(true);
        drop(d);
        if additive.is_none() {
            self.set_focus(Some(root), true);
        }
        self.dispatch_event(Event::new(EventKind::Change, root).not_cancelable());
        true
    }

    #[cfg(feature = "a11y")]
    pub(crate) fn tree_accessibility_action(
        &mut self,
        node: NodeId,
        action: accesskit::Action,
    ) -> bool {
        let root = self.dom().tree_root(node);
        let Some(root) =
            root.filter(|&root| node != root && self.inner.borrow().trees.contains_key(&root))
        else {
            return false;
        };
        if !is(&self.dom(), node, ident::LI) {
            return false;
        }
        match action {
            accesskit::Action::Expand | accesskit::Action::Collapse => {
                let _ = self.tree_set_expanded(root, node, action == accesskit::Action::Expand);
            }
            accesskit::Action::Click | accesskit::Action::Focus => {
                let _ = self.tree_select(
                    root,
                    node,
                    Default::default(),
                    action == accesskit::Action::Focus,
                );
                self.set_focus(Some(root), true);
            }
            _ => return false,
        }
        true
    }
}

impl TreeHandle {
    /// Read one realized item's text using its owned role=label or plain content.
    pub fn item_text(self, doc: &Document, item: NodeId) -> Result<String, String> {
        diagnosed(doc, self.validate(doc))?;
        let d = doc.inner.borrow();
        let result: Result<String, String> = (|| {
            if !d.trees[&self.node].rows.iter().any(|r| r.node == item)
                || d.dom.tree_root(item) != Some(self.node)
            {
                return Err("item belongs to another tree".into());
            }
            let n = text_target(&d, item)?;
            Ok(if n == item {
                own_text(&d.dom, item)
            } else {
                d.dom.text_content(n)
            })
        })();
        if let Err(message) = &result {
            error(&d, message.clone());
        }
        result
    }
    /// Change only the owned label. Source-managed items submit a versioned edit.
    pub fn set_item_text(self, doc: &mut Document, item: NodeId, text: &str) -> Result<(), String> {
        diagnosed(doc, self.validate(doc))?;
        let result = (|| {
            let d = doc.inner.borrow();
            if !d.trees[&self.node].rows.iter().any(|r| r.node == item)
                || d.dom.tree_root(item) != Some(self.node)
            {
                return Err("item belongs to another tree".into());
            }
            let n = text_target(&d, item)?;
            if d.composition_origin
                .is_some_and(|c| c == n || d.dom.ancestors(c).any(|p| p == n))
            {
                return Err("finish native composition before changing item text".into());
            }
            #[cfg(feature = "vtree")]
            if let Some(id) = d
                .dom
                .get_attribute(item, ident::TREE_SOURCE_ID)
                .and_then(|s| s.parse::<u64>().ok())
            {
                let field = d
                    .dom
                    .get_attribute(n, ident::FIELD)
                    .map(Arc::<str>::from)
                    .ok_or("source label has no field binding")?;
                drop(d);
                return source::edit::set_text(self, doc, source::ItemId(id), field, text);
            }
            drop(d);
            write_owned_text(&mut doc.inner.borrow_mut(), item, n, text)
        })();
        diagnosed(doc, result)
    }
    fn validate(self, doc: &Document) -> Result<(), String> {
        doc.inner
            .borrow()
            .trees
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .map(|_| ())
            .ok_or_else(|| "stale tree handle".into())
    }
    /// Root element of this instance.
    pub fn node(self) -> NodeId {
        self.node
    }
    /// Expand/collapse an authored item while retaining its DOM children.
    pub fn set_expanded(
        self,
        doc: &mut Document,
        item: NodeId,
        expanded: bool,
    ) -> Result<(), String> {
        diagnosed(doc, self.validate(doc))?;
        doc.tree_set_expanded(self.node, item, expanded)
    }
    /// Select a visible authored item, using native modifier semantics.
    pub fn select(
        self,
        doc: &mut Document,
        item: NodeId,
        modifiers: Modifiers,
    ) -> Result<(), String> {
        diagnosed(doc, self.validate(doc))?;
        doc.tree_select(self.node, item, modifiers, false)
    }
    /// Active realized item, independent of selection.
    pub fn active(self, doc: &Document) -> Option<NodeId> {
        let d = doc.inner.borrow();
        let s = d
            .trees
            .get(&self.node)
            .filter(|s| s.binding == self.binding)?;
        s.rows
            .iter()
            .find(|r| s.active.as_ref() == Some(&r.key))
            .map(|r| r.node)
    }
    /// Selected authored/realized items in tree order, including collapsed items.
    pub fn selected(self, doc: &Document) -> Vec<NodeId> {
        let d = doc.inner.borrow();
        d.trees
            .get(&self.node)
            .filter(|s| s.binding == self.binding)
            .map_or_else(Vec::new, |s| {
                s.rows
                    .iter()
                    .filter(|r| s.is_selected(&r.key))
                    .map(|r| r.node)
                    .collect()
            })
    }
}

fn text_target(d: &DocInner, item: NodeId) -> Result<NodeId, String> {
    if let Some(n) = owned_role(d, item, ident::LABEL) {
        return Ok(n);
    }
    if d.dom
        .children(item)
        .any(|n| Some(n) != d.dom.tree_group(item) && d.dom.get(n).is_some_and(|n| n.is_element()))
    {
        return Err("composite tree content has no owned [role=label]".into());
    }
    Ok(item)
}
fn own_text(dom: &Dom, item: NodeId) -> String {
    dom.children(item)
        .filter_map(|n| match &dom.node(n).kind {
            NodeKind::Text(t) => Some(t.as_str()),
            _ => None,
        })
        .collect()
}

fn owned_role(d: &DocInner, item: NodeId, role: &str) -> Option<NodeId> {
    d.dom.tree_role_with(item, role, |n| {
        d.behaviors.get(&n).is_none_or(|b| b.is_empty())
            && d.styles
                .get(&n)
                .is_none_or(|s| s.rare().behavior.is_empty())
    })
}

fn write_owned_text(d: &mut DocInner, item: NodeId, n: NodeId, text: &str) -> Result<(), String> {
    if d.composition_origin
        .is_some_and(|c| c == n || d.dom.ancestors(c).any(|p| p == n))
    {
        return Err("finish native composition before changing item text".into());
    }
    if n == item {
        let children: Vec<_> = d
            .dom
            .children(item)
            .filter(|n| {
                d.dom
                    .get(*n)
                    .is_some_and(|n| matches!(n.kind, NodeKind::Text(_)))
            })
            .collect();
        for c in children {
            d.el_remove_node(c);
        }
        let node = d.dom.create_text(text);
        let before = d.dom.first_child(item);
        d.el_insert_before(item, node, before);
    } else {
        d.el_set_text_content(n, text);
    }
    Ok(())
}
