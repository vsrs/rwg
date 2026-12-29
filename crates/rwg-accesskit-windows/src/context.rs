// Copyright 2023 The AccessKit Authors. All rights reserved.
// Licensed under the Apache License, Version 2.0 (found in
// the LICENSE-APACHE file) or the MIT license (found in
// the LICENSE-MIT file), at your option.

use accesskit::{ActionHandler, ActionRequest, Point};
use accesskit_consumer::{FullNodeId, Tree};
use hashbrown::HashMap;
use std::fmt::{Debug, Formatter};
use std::sync::{Arc, Mutex, RwLock, RwLockReadGuard, atomic::AtomicBool};
use windows::core::ComObject;

use crate::{node::PlatformNode, util::*, window_handle::WindowHandle};

pub(crate) trait ActionHandlerNoMut {
    #[cfg(feature = "tree")]
    fn tree_selection(&self, _request: crate::TreeSelectionRequest) {}
    fn do_action(&self, request: ActionRequest);
    #[cfg(feature = "tree")]
    fn supports_tree_actions(&self) -> bool {
        false
    }
    #[cfg(feature = "vtree")]
    fn tree_action(&self, _request: crate::TreeRequest) {}
    #[cfg(feature = "vtree")]
    fn tree_error(&self, _message: String) {}
    #[cfg(feature = "table")]
    fn supports_table_actions(&self) -> bool {
        false
    }
    #[cfg(feature = "table")]
    fn table_action(&self, _request: crate::table::TableRequest) {}
    #[cfg(feature = "table")]
    fn table_error(&self, _message: String) {}
}

#[cfg(feature = "tree")]
pub(crate) struct TreeActionHandlerWrapper<H: crate::TreeActionHandler + Send>(pub Mutex<H>);
#[cfg(feature = "tree")]
impl<H: crate::TreeActionHandler + Send> ActionHandlerNoMut for TreeActionHandlerWrapper<H> {
    fn do_action(&self, request: ActionRequest) {
        self.0.lock().unwrap().do_action(request);
    }
    fn tree_selection(&self, request: crate::TreeSelectionRequest) {
        self.0.lock().unwrap().tree_selection(request);
    }
    fn supports_tree_actions(&self) -> bool {
        true
    }
    #[cfg(feature = "vtree")]
    fn tree_action(&self, request: crate::TreeRequest) {
        self.0.lock().unwrap().tree_action(request);
    }
    #[cfg(feature = "vtree")]
    fn tree_error(&self, message: String) {
        self.0.lock().unwrap().tree_error(message);
    }
}
#[cfg(all(feature = "table", feature = "tree"))]
pub(crate) struct SourceActionHandlerWrapper<
    H: crate::TreeActionHandler + crate::TableActionHandler + Send,
>(pub Mutex<H>);
#[cfg(all(feature = "table", feature = "tree"))]
impl<H: crate::TreeActionHandler + crate::TableActionHandler + Send> ActionHandlerNoMut
    for SourceActionHandlerWrapper<H>
{
    fn do_action(&self, request: ActionRequest) {
        self.0.lock().unwrap().do_action(request);
    }
    fn tree_selection(&self, request: crate::TreeSelectionRequest) {
        self.0.lock().unwrap().tree_selection(request);
    }
    fn supports_tree_actions(&self) -> bool {
        true
    }
    #[cfg(feature = "vtree")]
    fn tree_action(&self, request: crate::TreeRequest) {
        self.0.lock().unwrap().tree_action(request);
    }
    #[cfg(feature = "vtree")]
    fn tree_error(&self, message: String) {
        self.0.lock().unwrap().tree_error(message);
    }
    fn supports_table_actions(&self) -> bool {
        true
    }
    fn table_action(&self, request: crate::TableRequest) {
        self.0.lock().unwrap().table_action(request);
    }
    fn table_error(&self, message: String) {
        self.0.lock().unwrap().table_error(message);
    }
}

#[cfg(feature = "table")]
pub(crate) struct TableActionHandlerWrapper<H: crate::table::TableActionHandler + Send>(
    pub Mutex<H>,
);
#[cfg(feature = "table")]
impl<H: crate::table::TableActionHandler + Send> ActionHandlerNoMut
    for TableActionHandlerWrapper<H>
{
    fn do_action(&self, request: ActionRequest) {
        self.0.lock().unwrap().do_action(request);
    }
    fn supports_table_actions(&self) -> bool {
        true
    }
    fn table_action(&self, request: crate::table::TableRequest) {
        self.0.lock().unwrap().table_action(request);
    }
    fn table_error(&self, message: String) {
        self.0.lock().unwrap().table_error(message);
    }
}

pub(crate) struct ActionHandlerWrapper<H: ActionHandler + Send>(Mutex<H>);

impl<H: 'static + ActionHandler + Send> ActionHandlerWrapper<H> {
    pub(crate) fn new(inner: H) -> Self {
        Self(Mutex::new(inner))
    }
}

impl<H: ActionHandler + Send> ActionHandlerNoMut for ActionHandlerWrapper<H> {
    fn do_action(&self, request: ActionRequest) {
        self.0.lock().unwrap().do_action(request)
    }
}

pub(crate) struct Context {
    pub(crate) hwnd: WindowHandle,
    pub(crate) tree: RwLock<Tree>,
    pub(crate) action_handler: Arc<dyn ActionHandlerNoMut + Send + Sync>,
    pub(crate) is_placeholder: AtomicBool,
    platform_nodes: Mutex<HashMap<FullNodeId, ComObject<PlatformNode>>>,
    #[cfg(any(feature = "table", feature = "vtree"))]
    pub(crate) source_updates: (Mutex<u64>, std::sync::Condvar),
    #[cfg(feature = "table")]
    pub(crate) virtual_peers: Mutex<HashMap<FullNodeId, crate::table::VirtualPeer>>,
    #[cfg(feature = "table")]
    pub(crate) virtual_events: Mutex<Vec<FullNodeId>>,
}

impl Debug for Context {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("hwnd", &self.hwnd)
            .field("tree", &self.tree)
            .field("action_handler", &"ActionHandler")
            .field("is_placeholder", &self.is_placeholder)
            .finish()
    }
}

impl Context {
    pub(crate) fn new(
        hwnd: WindowHandle,
        tree: Tree,
        action_handler: Arc<dyn ActionHandlerNoMut + Send + Sync>,
        is_placeholder: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            hwnd,
            tree: RwLock::new(tree),
            action_handler,
            is_placeholder: AtomicBool::new(is_placeholder),
            platform_nodes: Mutex::new(HashMap::new()),
            #[cfg(any(feature = "table", feature = "vtree"))]
            source_updates: (Mutex::new(0), std::sync::Condvar::new()),
            #[cfg(feature = "table")]
            virtual_peers: Mutex::new(HashMap::new()),
            #[cfg(feature = "table")]
            virtual_events: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn read_tree(&self) -> RwLockReadGuard<'_, Tree> {
        self.tree.read().unwrap()
    }

    pub(crate) fn client_top_left(&self) -> Point {
        client_top_left(self.hwnd)
    }

    pub(crate) fn do_action(&self, request: ActionRequest) {
        self.action_handler.do_action(request);
    }

    pub(crate) fn get_or_create_platform_node(
        self: &Arc<Self>,
        id: FullNodeId,
    ) -> ComObject<PlatformNode> {
        let mut platform_nodes = self.platform_nodes.lock().unwrap();
        if let Some(result) = platform_nodes.get(&id) {
            return result.clone();
        }

        let result = PlatformNode::new(self, id);
        platform_nodes.insert(id, result.clone());
        result
    }

    pub(crate) fn remove_platform_node(&self, id: FullNodeId) {
        let mut platform_nodes = self.platform_nodes.lock().unwrap();
        platform_nodes.remove(&id);
    }
}
