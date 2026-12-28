//! AT-SPI callbacks run off-thread. Only DocumentRemote crosses that boundary.
use accesskit_unix::Adapter;
use rwg_engine::{
    AccessibilitySent, Document, DocumentRemote,
    accesskit::{
        ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, Rect, TreeUpdate,
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct Activation(DocumentRemote, Arc<AtomicBool>);
impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.1.store(true, Ordering::Release);
        self.0.post(|_| {});
        None
    }
}
struct Actions(DocumentRemote);
impl ActionHandler for Actions {
    fn do_action(&mut self, req: ActionRequest) {
        self.0.post(move |doc| {
            doc.accessibility_action(&req);
        });
    }
}
struct Deactivate;
impl DeactivationHandler for Deactivate {
    fn deactivate_accessibility(&mut self) {}
}

pub struct Accessibility {
    adapter: Adapter,
    focused: bool,
    initial: Arc<AtomicBool>,
    sent: AccessibilitySent,
}
impl Accessibility {
    pub fn new(doc: &Document) -> Self {
        let initial = Arc::new(AtomicBool::new(true));
        let adapter = Adapter::new(
            Activation(doc.remote(), initial.clone()),
            Actions(doc.remote()),
            Deactivate,
        );
        Self {
            adapter,
            focused: false,
            initial,
            sent: Default::default(),
        }
    }
    pub fn focus(&mut self, focused: bool) {
        if self.focused != focused {
            self.focused = focused;
            self.adapter.update_window_focus_state(focused);
        }
    }
    pub fn update(&mut self, doc: &Document, scale: f32, view: Option<rwg_dom::NodeId>) {
        self.adapter.update_if_active(|| {
            if self.initial.swap(false, Ordering::AcqRel) {
                doc.accessibility_initial(view, scale.into(), &mut self.sent)
            } else if let Some(root) = view {
                doc.accessibility_view_update(root, scale.into(), &mut self.sent)
            } else {
                doc.accessibility_update(scale.into(), &mut self.sent)
            }
        });
    }
    pub fn bounds(&mut self, (x, y): (i32, i32), w: i32, h: i32, [l, r, t, b]: [i32; 4]) {
        let rect =
            |a: i32, b: i32, c: i32, d: i32| Rect::new(a.into(), b.into(), c.into(), d.into());
        self.adapter.set_root_window_bounds(
            rect(x - l, y - t, x + w + r, y + h + b),
            rect(x, y, x + w, y + h),
        );
    }
}
