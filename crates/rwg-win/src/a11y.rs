//! UI Automation for the window (ADR-0201, feature `a11y`): an AccessKit
//! Windows adapter (`rwg-accesskit-windows`, ADR-0226) publishes the
//! document's accessibility tree (`Document::accessibility_tree`) and hands
//! back what an assistive technology asks for.
//!
//! - **The tree** is built when a client first asks (`WM_GETOBJECT`).
//!   After a pump that changed something, what differs from the tree sent
//!   is sent (ADR-0209) - at once when focus moved, else at most every
//!   [`THROTTLE`]: a hover or an animation pumps every frame, and the tree
//!   is built whole to find what changed. Only while a client listens:
//!   `update_if_active` doesn't build it otherwise.
//! - **Events** the adapter raises can send `WM_GETOBJECT` back to the
//!   window, so the window raises them from its deferred queue, with no
//!   borrow of its state held (ADR-0067).
//! - **Actions** may arrive on another thread: they're queued, and a posted
//!   message has the window's thread carry them out and pump.
//! - **A view's window** (ADR-0188) has an adapter of its own, with the
//!   view's tree (ADR-0211). The page's window drives them all: their
//!   updates follow its pumps, and its timer and its action message serve
//!   them too.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rwg_accesskit_windows::{Adapter, QueuedEvents};
use rwg_dom::NodeId;
use rwg_engine::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use rwg_engine::{AccessibilitySent, Document};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SetTimer, WM_APP};

/// Posted when an assistive technology queued an action.
pub(crate) const WM_APP_A11Y_ACTION: u32 = WM_APP + 2;

/// The `SetTimer` id that sends a held-back update.
pub(crate) const A11Y_TIMER: usize = crate::timers::A11Y;

/// The least time between two updates, unless focus moved (ADR-0209).
const THROTTLE: Duration = Duration::from_millis(100);

/// A window's adapter, and what it last sent.
pub(crate) struct A11y {
    adapter: Adapter,
    /// the page's window: it runs the timer and the actions
    owner: HWND,
    /// the view this window shows; `None` = the page (ADR-0211)
    view: Option<NodeId>,
    actions: Arc<Mutex<Vec<QueuedAction>>>,
    /// the tree the adapter has
    sent: AccessibilitySent,
    /// the focus of the last update
    last_focus: Option<NodeId>,
    /// when the last update was sent
    last_sent: Option<Instant>,
    /// a change is held back; [`A11Y_TIMER`] is running to send it
    held: bool,
}

/// Queues an action and wakes the window's thread to carry it out. The
/// handle is kept as its raw value: it's a process-wide id, and posting to
/// it is fine from any thread.
struct Actions {
    queue: Arc<Mutex<Vec<QueuedAction>>>,
    hwnd: isize,
}

enum QueuedAction {
    Standard(ActionRequest),
    #[cfg(feature = "tree")]
    TreeSelection(rwg_accesskit_windows::TreeSelectionRequest),
    #[cfg(feature = "vtree")]
    Tree(rwg_accesskit_windows::TreeRequest),
    #[cfg(feature = "tree")]
    TreeError(String),
    #[cfg(feature = "table")]
    Table(rwg_accesskit_windows::TableRequest),
    #[cfg(feature = "table")]
    TableError(String),
}

#[cfg(feature = "tree")]
impl rwg_accesskit_windows::TreeActionHandler for Actions {
    #[cfg(feature = "vtree")]
    fn tree_action(&mut self, request: rwg_accesskit_windows::TreeRequest) {
        self.push_tree(QueuedAction::Tree(request));
    }
    fn tree_selection(&mut self, request: rwg_accesskit_windows::TreeSelectionRequest) {
        self.push_tree(QueuedAction::TreeSelection(request));
    }
    fn tree_error(&mut self, message: String) {
        self.push_tree(QueuedAction::TreeError(message));
    }
}
#[cfg(feature = "tree")]
impl Actions {
    fn push_tree(&self, action: QueuedAction) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(action);
        }
        // SAFETY: Posting to a stale window simply fails.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_APP_A11Y_ACTION,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[cfg(feature = "table")]
impl rwg_accesskit_windows::TableActionHandler for Actions {
    fn table_error(&mut self, message: String) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(QueuedAction::TableError(message));
        }
        // SAFETY: Posting to a stale window simply fails.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_APP_A11Y_ACTION,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    fn table_action(&mut self, request: rwg_accesskit_windows::TableRequest) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(QueuedAction::Table(request));
        }
        // SAFETY: Posting to a stale window simply fails.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_APP_A11Y_ACTION,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(QueuedAction::Standard(request));
        }
        // SAFETY: PostMessageW may be called from any thread, with a stale
        // handle too (it fails)
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_APP_A11Y_ACTION,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Builds the first tree when a client asks for one.
struct Activation<'d, 's> {
    doc: &'d Document,
    view: Option<NodeId>,
    scale: f64,
    sent: &'s mut AccessibilitySent,
}

impl ActivationHandler for Activation<'_, '_> {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        Some(windows_access_keys(
            self.doc
                .accessibility_initial(self.view, self.scale, self.sent),
        ))
    }
}

/// Windows' form of an access key (ADR-0226): an `accesskey` the page wrote
/// without `Alt+` is Alt and that key here, as the engine handles it, so
/// `Alt+` goes before it - `accesskey="s"` reads "Alt+S", as a native
/// button's does. One that names Alt already is left as written.
fn windows_access_keys(mut tree: TreeUpdate) -> TreeUpdate {
    for (_, node) in &mut tree.nodes {
        if let Some(k) = node.access_key()
            && !k.to_ascii_lowercase().contains("alt+")
        {
            // a letter as Windows shows it: upper case
            let k = if k.chars().count() == 1 {
                k.to_uppercase()
            } else {
                k.to_string()
            };
            node.set_access_key(format!("Alt+{k}"));
        }
    }
    tree
}

impl A11y {
    /// The adapter for `hwnd`, created (UI Automation set up) before any
    /// `WM_GETOBJECT` can arrive. `owner` is the page's window (`hwnd`
    /// itself for the page's); `view` the view `hwnd` shows.
    pub(crate) fn new(hwnd: HWND, owner: HWND, view: Option<NodeId>) -> Self {
        let actions = Arc::new(Mutex::new(Vec::new()));
        let handler = Actions {
            queue: actions.clone(),
            hwnd: owner.0 as isize,
        };
        #[cfg(all(feature = "table", feature = "tree"))]
        let adapter = Adapter::new_with_source_handlers(hwnd, false, handler);
        #[cfg(all(feature = "tree", not(feature = "table")))]
        let adapter = Adapter::new_with_tree_handler(hwnd, false, handler);
        #[cfg(all(feature = "table", not(feature = "tree")))]
        let adapter = Adapter::new_with_table_handler(hwnd, false, handler);
        #[cfg(not(any(feature = "table", feature = "tree")))]
        let adapter = Adapter::new(hwnd, false, handler);
        A11y {
            adapter,
            owner,
            view,
            actions,
            sent: AccessibilitySent::default(),
            last_focus: None,
            last_sent: None,
            held: false,
        }
    }

    /// Answer `WM_GETOBJECT`: `None` passes it to `DefWindowProc`. The
    /// result must be turned into an `LRESULT` with no borrow of the
    /// window's state held, as that may send `WM_GETOBJECT` again.
    pub(crate) fn get_object(
        &mut self,
        doc: &Document,
        scale: f32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<impl Into<LRESULT>> {
        let mut activation = Activation {
            doc,
            view: self.view,
            scale: f64::from(scale),
            sent: &mut self.sent,
        };
        self.adapter
            .handle_wm_getobject(wparam, lparam, &mut activation)
    }

    /// After a pump: send what changed if a client listens - at once when
    /// focus moved or none was sent for [`THROTTLE`], else when
    /// [`A11Y_TIMER`] fires (started here). The events to raise, from the
    /// deferred queue.
    pub(crate) fn update(
        &mut self,
        doc: &Document,
        scale: f32,
        changed: bool,
    ) -> Option<QueuedEvents> {
        let moved = doc.accessibility_focus_node() != self.last_focus;
        if !changed && !moved {
            return None;
        }
        let wait = self
            .last_sent
            .map_or(Duration::ZERO, |t| THROTTLE.saturating_sub(t.elapsed()));
        if moved || wait.is_zero() {
            return self.send(doc, scale);
        }
        if !self.held {
            self.held = true;
            // SAFETY: a plain timer call on the page's live window
            unsafe {
                SetTimer(
                    Some(self.owner),
                    A11Y_TIMER,
                    wait.as_millis().max(1) as u32,
                    None,
                );
            }
        }
        None
    }

    /// [`A11Y_TIMER`] fired: send the change held back.
    pub(crate) fn send_held(&mut self, doc: &Document, scale: f32) -> Option<QueuedEvents> {
        if self.held {
            self.send(doc, scale)
        } else {
            None
        }
    }

    fn send(&mut self, doc: &Document, scale: f32) -> Option<QueuedEvents> {
        // the timer is the page's window's, shared by every adapter: it
        // stops when it fires, and sends what any of them still holds
        self.held = false;
        self.last_focus = doc.accessibility_focus_node();
        self.last_sent = Some(Instant::now());
        let (sent, view, scale) = (&mut self.sent, self.view, f64::from(scale));
        self.adapter.update_if_active(|| {
            windows_access_keys(match view {
                None => doc.accessibility_update(scale, sent),
                Some(root) => doc.accessibility_view_update(root, scale, sent),
            })
        })
    }

    /// The window gained or lost the keyboard focus.
    pub(crate) fn window_focus(&mut self, focused: bool) -> Option<QueuedEvents> {
        self.adapter.update_window_focus_state(focused)
    }

    /// Carry out the queued actions; whether the document needs a pump.
    pub(crate) fn run_actions(&mut self, doc: &mut Document) -> bool {
        let queued = match self.actions.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => return false,
        };
        let mut pump = false;
        for r in &queued {
            match r {
                #[cfg(feature = "tree")]
                QueuedAction::TreeSelection(r) => {
                    use rwg_accesskit_windows::TreeSelectionAction as A;
                    pump |= doc.accessibility_tree_selection(
                        r.node,
                        match r.action {
                            A::Select => None,
                            A::Add => Some(true),
                            A::Remove => Some(false),
                        },
                    );
                }
                #[cfg(feature = "tree")]
                QueuedAction::TreeError(message) => {
                    doc.diagnostics().emit(rwg_engine::Diagnostic::new(
                        rwg_engine::DiagnosticLevel::Error,
                        "engine.tree.accessibility",
                        message.clone(),
                    ));
                }
                #[cfg(feature = "vtree")]
                QueuedAction::Tree(r) => {
                    use rwg_accesskit_windows::TreeAction as A;
                    use rwg_engine::tree::source::{AccessibilityTreeAction as E, ItemId, Parent};
                    let action = match r.action {
                        A::Publish => E::Publish,
                        A::Realize => E::Realize,
                        A::Focus => E::Focus,
                        A::Select => E::Select,
                        A::Add => E::Add,
                        A::Remove => E::Remove,
                        A::Expand => E::Expand,
                        A::Collapse => E::Collapse,
                    };
                    pump |= doc.accessibility_tree_request(
                        rwg_dom::node_from_key(r.root.0),
                        r.binding,
                        r.parent.map_or(Parent::Root, |id| Parent::Item(ItemId(id))),
                        r.generation,
                        r.index,
                        r.item.map(ItemId),
                        action,
                    );
                }
                #[cfg(feature = "table")]
                QueuedAction::TableError(message) => {
                    doc.diagnostics().emit(rwg_engine::Diagnostic::new(
                        rwg_engine::DiagnosticLevel::Error,
                        "engine.table.accessibility",
                        message.clone(),
                    ))
                }
                QueuedAction::Standard(r) => pump |= doc.accessibility_action(r),
                #[cfg(feature = "table")]
                QueuedAction::Table(r) => {
                    use rwg_accesskit_windows::TableAction as A;
                    use rwg_engine::table::AccessibilityTableAction as E;
                    let action = match r.action {
                        A::Realize => E::Realize,
                        A::Focus => E::Focus,
                        A::Select => E::Select,
                        A::Add => E::Add,
                        A::Remove => E::Remove,
                        A::Publish => E::Publish,
                    };
                    let table = rwg_dom::node_from_key(r.table.0);
                    pump |= doc.accessibility_table_request(
                        table,
                        &r.generation,
                        r.row,
                        r.column,
                        action,
                    );
                }
            }
        }
        pump
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwg_engine::accesskit::{Node, NodeId as AkId, Role, TreeId, TreeInfo};

    /// An access key without Alt gets Windows' `Alt+` (a letter in upper
    /// case); one naming Alt, or none, is left as it is (ADR-0226).
    #[test]
    fn an_access_key_gets_alt_on_windows() {
        let key = |k: Option<&str>| {
            let mut n = Node::new(Role::Button);
            if let Some(k) = k {
                n.set_access_key(k);
            }
            let tree = TreeUpdate {
                nodes: vec![(AkId(1), n)],
                tree: Some(TreeInfo::new(AkId(1))),
                tree_id: TreeId::ROOT,
                focus: AkId(1),
            };
            windows_access_keys(tree).nodes[0]
                .1
                .access_key()
                .map(str::to_string)
        };
        assert_eq!(key(Some("s")).as_deref(), Some("Alt+S"));
        assert_eq!(key(Some("\u{0444}")).as_deref(), Some("Alt+\u{0424}"));
        assert_eq!(key(Some("F5")).as_deref(), Some("Alt+F5"));
        assert_eq!(key(Some("Alt+S")).as_deref(), Some("Alt+S"));
        assert_eq!(key(Some("Ctrl+Alt+Q")).as_deref(), Some("Ctrl+Alt+Q"));
        assert_eq!(key(None), None);
    }
}
