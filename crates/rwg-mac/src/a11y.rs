//! VoiceOver for a window (ADR-0201, ADR-0248, feature `a11y`): AccessKit's
//! macOS adapter (rwg's copy, `rwg-accesskit-macos`, ADR-0252) publishes the document's accessibility tree
//! (`Document::accessibility_tree`) on the page's view and hands back what
//! an assistive technology asks for.
//!
//! - **The adapter subclasses the view** (`SubclassingAdapter`): it answers
//!   the `NSAccessibility` questions itself, and asks for the first tree
//!   when one comes (`request_initial_tree`) - built from the window's
//!   state, unless a handler has it borrowed just then.
//! - **Updates.** After a pump that changed something, what differs from
//!   the tree sent is sent (ADR-0209) - at once when focus moved, else at
//!   most every [`THROTTLE`]; only while VoiceOver listens. The events the
//!   adapter returns are raised after the window's state is released.
//! - **Actions** come on the main thread; each is queued on the main
//!   dispatch queue, which runs it on the document and pumps.
//! - **Coordinates** are physical px, as AccessKit's are: the tree is built
//!   at the window's backing scale.
//! - **A view's window** (ADR-0254) has an adapter of its own, with the
//!   view's tree (`accessibility_view_tree`, ADR-0211), as on Windows. The
//!   page's window drives them all: their updates follow its pumps, and
//!   their actions run on its document.

use std::time::{Duration, Instant};

use rwg_accesskit_macos::{QueuedEvents, SubclassingAdapter};
use rwg_dom::NodeId;
use rwg_engine::accesskit::{ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use rwg_engine::{AccessibilitySent, Document};

/// The least time between two updates, unless focus moved (ADR-0209).
const THROTTLE: Duration = Duration::from_millis(100);

/// A window's adapter, and what it last sent.
pub(crate) struct A11y {
    adapter: SubclassingAdapter,
    /// the tree the adapter has
    pub(crate) sent: AccessibilitySent,
    last_focus: Option<NodeId>,
    last_sent: Option<Instant>,
    /// a change is held back; a delayed block sends it
    held: bool,
    /// the view this adapter's window shows; `None` = the page (ADR-0211)
    view: Option<NodeId>,
}

/// Builds the first tree when VoiceOver first asks.
struct Activation {
    window: rwg_engine::Window,
    view: Option<NodeId>,
}

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let page = crate::platform::view_of(self.window)?;
        page.initial_tree(self.view)
    }
}

/// Runs an action on the main queue, with the window's state free.
struct Actions {
    window: rwg_engine::Window,
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let window = self.window;
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(v) = crate::platform::view_of(window) {
                v.with_state(|s, v| {
                    if s.doc.accessibility_action(&request) {
                        s.pump_and_present(v);
                    }
                });
            }
        });
    }
}

impl A11y {
    /// The adapter for `view`, which shows the page of `window`, or its
    /// view at `root`. Made before the view is shown, as AppKit asks the
    /// view itself from then on.
    pub(crate) fn new(
        view: &crate::view::RwgView,
        window: rwg_engine::Window,
        root: Option<NodeId>,
    ) -> Self {
        let ptr = view as *const crate::view::RwgView as *mut std::ffi::c_void;
        let activation = Activation { window, view: root };
        // SAFETY: a live NSView, which the adapter retains
        let adapter = unsafe { SubclassingAdapter::new(ptr, activation, Actions { window }) };
        A11y {
            adapter,
            sent: AccessibilitySent::default(),
            last_focus: None,
            last_sent: None,
            held: false,
            view: root,
        }
    }

    /// The whole tree, sent from now on.
    pub(crate) fn whole(&mut self, doc: &Document, scale: f32) -> TreeUpdate {
        let scale = f64::from(scale);
        doc.accessibility_initial(self.view, scale, &mut self.sent)
    }

    /// After a pump: send what changed if VoiceOver listens - at once when
    /// focus moved or none was sent for [`THROTTLE`], else later (`wait`
    /// asks the caller to come back then). The events to raise.
    pub(crate) fn update(
        &mut self,
        doc: &Document,
        scale: f32,
        changed: bool,
    ) -> (Option<QueuedEvents>, Option<Duration>) {
        let moved = doc.accessibility_focus_node() != self.last_focus;
        if !changed && !moved {
            return (None, None);
        }
        let wait = self
            .last_sent
            .map_or(Duration::ZERO, |t| THROTTLE.saturating_sub(t.elapsed()));
        if moved || wait.is_zero() {
            return (self.send(doc, scale), None);
        }
        if self.held {
            return (None, None);
        }
        self.held = true;
        (None, Some(wait))
    }

    /// The held-back change, now.
    pub(crate) fn send_held(&mut self, doc: &Document, scale: f32) -> Option<QueuedEvents> {
        if self.held {
            self.send(doc, scale)
        } else {
            None
        }
    }

    fn send(&mut self, doc: &Document, scale: f32) -> Option<QueuedEvents> {
        self.held = false;
        self.last_focus = doc.accessibility_focus_node();
        self.last_sent = Some(Instant::now());
        let (sent, view, scale) = (&mut self.sent, self.view, f64::from(scale));
        self.adapter.update_if_active(|| match view {
            None => doc.accessibility_update(scale, sent),
            Some(root) => doc.accessibility_view_update(root, scale, sent),
        })
    }

    /// The view gained or lost the keyboard focus (its window became key,
    /// or stopped being).
    pub(crate) fn focus(&mut self, focused: bool) -> Option<QueuedEvents> {
        self.adapter.update_view_focus_state(focused)
    }
}
