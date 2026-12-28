//! Native drag sessions. See docs/adrs/ADR-0301.md.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub mod source;
use crate::events::{Event, EventData, Modifiers};
use crate::{Document, EventKind, Window};
pub use rwg_clipboard::{DataObject, DroppedFile, DroppedFileKind};
use rwg_dom::NodeId;
use rwg_geom::Point;
use rwg_value::Value;
use rwg_value::names::ident;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use source::{Drag, DragResult};
use std::any::Any;
use std::cell::{Ref, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropError {
    /// Unsupported data is a normal refusal, not a diagnostic error.
    Rejected,
    Data(String),
    HandlerPanicked,
}
impl std::fmt::Display for DropError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected => f.write_str("drop rejected"),
            Self::Data(s) => f.write_str(s),
            Self::HandlerPanicked => f.write_str("drop handler panicked"),
        }
    }
}
impl std::error::Error for DropError {}
impl From<rwg_clipboard::ClipboardError> for DropError {
    fn from(e: rwg_clipboard::ClipboardError) -> Self {
        Self::Data(e.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropOutcome {
    Dropped {
        accepted: bool,
    },
    /// Native leave also covers cancellation where the platform cannot
    /// distinguish it from leaving the receiving window.
    Aborted,
    Failed(DropError),
    WindowClosed,
}

/// Hooks run on the UI thread, without a document or native window-state
/// borrow. `finish` runs exactly once for every successful `prepare`, before
/// the offered DataObject is released. Use Window::post for application UI.
pub trait DropHandler: 'static {
    type Payload: 'static;
    fn prepare(&mut self, source: &DataObject) -> Result<Self::Payload, DropError>;
    fn preview(&self, payload: &Self::Payload) -> Value;
    fn read(
        &mut self,
        source: &DataObject,
        payload: &mut Self::Payload,
    ) -> Result<Value, DropError>;
    fn finish(&mut self, source: &DataObject, payload: Self::Payload, outcome: DropOutcome);
}

#[derive(Default)]
pub struct FileDropHandler;
impl DropHandler for FileDropHandler {
    type Payload = Vec<DroppedFile>;
    fn prepare(&mut self, source: &DataObject) -> Result<Self::Payload, DropError> {
        if !source.has_files() {
            return Err(DropError::Rejected);
        }
        let files = source.files()?;
        if files.is_empty() {
            Err(DropError::Rejected)
        } else {
            Ok(files)
        }
    }
    fn preview(&self, files: &Self::Payload) -> Value {
        file_values(files)
    }
    fn read(&mut self, source: &DataObject, files: &mut Self::Payload) -> Result<Value, DropError> {
        // GetData availability and contents may have changed since enter.
        *files = source.files()?;
        if files.is_empty() {
            return Err(DropError::Rejected);
        }
        Ok(file_values(files))
    }
    fn finish(&mut self, _: &DataObject, _: Self::Payload, _: DropOutcome) {}
}
fn file_values(files: &[DroppedFile]) -> Value {
    Value::Array(
        files
            .iter()
            .map(|f| {
                Value::Map(vec![
                    ("name".into(), Value::String(f.name.clone().into())),
                    ("kind".into(), Value::String(f.kind.as_str().into())),
                    (
                        "path".into(),
                        Value::String(f.path.to_string_lossy().into_owned().into()),
                    ),
                ])
            })
            .collect(),
    )
}

type Payload = Rc<RefCell<Option<Box<dyn Any>>>>;
pub(crate) trait ErasedHandler {
    fn prepare(&mut self, source: &DataObject) -> Result<Box<dyn Any>, DropError>;
    fn preview(&self, payload: &dyn Any) -> Value;
    fn read(&mut self, source: &DataObject, payload: &mut dyn Any) -> Result<Value, DropError>;
    fn finish(&mut self, source: &DataObject, payload: Box<dyn Any>, outcome: DropOutcome);
}
struct Handler<H>(H);
pub(crate) fn erase<H: DropHandler>(h: H) -> Box<dyn ErasedHandler> {
    Box::new(Handler(h))
}
impl<H: DropHandler> ErasedHandler for Handler<H> {
    fn prepare(&mut self, s: &DataObject) -> Result<Box<dyn Any>, DropError> {
        self.0.prepare(s).map(|p| Box::new(p) as Box<dyn Any>)
    }
    fn preview(&self, p: &dyn Any) -> Value {
        self.0
            .preview(p.downcast_ref::<H::Payload>().expect("drop payload type"))
    }
    fn read(&mut self, s: &DataObject, p: &mut dyn Any) -> Result<Value, DropError> {
        self.0.read(
            s,
            p.downcast_mut::<H::Payload>().expect("drop payload type"),
        )
    }
    fn finish(&mut self, s: &DataObject, p: Box<dyn Any>, o: DropOutcome) {
        self.0.finish(
            s,
            *p.downcast::<H::Payload>().expect("drop payload type"),
            o,
        );
    }
}
pub(crate) type HandlerSlot = Rc<RefCell<Option<Box<dyn ErasedHandler>>>>;
fn invoke<T>(f: impl FnOnce() -> T) -> Result<T, DropError> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| DropError::HandlerPanicked)
}
fn report(error: &DropError) {
    if *error != DropError::Rejected {
        crate::host::diagnostics().emit(crate::Diagnostic::new(
            crate::DiagnosticLevel::Error,
            ident::DROP,
            error.to_string(),
        ));
    }
}

/// Shared event data. Cloning an event never copies the offered file list.
#[derive(Clone)]
pub struct DragData {
    pub session: u64,
    pub pos: Point,
    pub mods: Modifiers,
    pub related_target: Option<NodeId>,
    pub preview: Rc<Value>,
    /// Available only for the actual drop, after read() has succeeded.
    pub data: Option<Rc<Value>>,
    payload: Payload,
}
impl std::fmt::Debug for DragData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DragData")
            .field("session", &self.session)
            .field("pos", &self.pos)
            .finish_non_exhaustive()
    }
}
impl DragData {
    /// A scoped typed borrow. External payloads return to finish at session
    /// end. Local payloads stay with the source across leave and re-entry.
    pub fn payload<T: 'static>(&self) -> Option<Ref<'_, T>> {
        Ref::filter_map(self.payload.try_borrow().ok()?, |p| {
            let value = p.as_deref()?;
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            if let Some(local) = value.downcast_ref::<source::Local>() {
                return local.0.downcast_ref();
            }
            value.downcast_ref()
        })
        .ok()
    }
}

/// Backend-owned session: native calls in hooks never execute under an
/// AppState/Document borrow. Its destructor also covers unexpected teardown.
pub struct NativeDropSession {
    window: Window,
    source: DataObject,
    handler: Option<Box<dyn ErasedHandler>>,
    slot: HandlerSlot,
    offer: DragData,
    target: Option<NodeId>,
}
impl NativeDropSession {
    pub fn prepare(window: Window, source: DataObject) -> Result<Self, DropError> {
        let slot = crate::window::drop_handler_slot(window).ok_or(DropError::Rejected)?;
        Self::prepare_with(window, source, slot)
    }

    fn prepare_with(
        window: Window,
        source: DataObject,
        slot: HandlerSlot,
    ) -> Result<Self, DropError> {
        let mut handler = slot.borrow_mut().take().ok_or(DropError::Rejected)?;
        let result = invoke(|| handler.prepare(&source)).and_then(|r| r);
        let payload = match result {
            Ok(p) => p,
            Err(e) => {
                *slot.borrow_mut() = Some(handler);
                report(&e);
                return Err(e);
            }
        };
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut session = Self {
            window,
            source,
            handler: Some(handler),
            slot,
            offer: DragData {
                session: NEXT.fetch_add(1, Ordering::Relaxed),
                pos: Point::new(0.0, 0.0),
                mods: Modifiers::default(),
                related_target: None,
                preview: Rc::new(Value::Undefined),
                data: None,
                payload: Rc::new(RefCell::new(Some(payload))),
            },
            target: None,
        };
        let preview = invoke(|| {
            session
                .handler
                .as_ref()
                .unwrap()
                .preview(session.offer.payload.borrow().as_deref().unwrap())
        });
        match preview {
            Ok(p) => {
                session.offer.preview = Rc::new(p);
                Ok(session)
            }
            Err(e) => {
                report(&e);
                session.finish(DropOutcome::Failed(e.clone()));
                Err(e)
            }
        }
    }

    pub fn over(&mut self, pos: Point, mods: Modifiers) -> bool {
        self.offer.pos = pos;
        self.offer.mods = mods;
        let mut accepted = false;
        let offer = &self.offer;
        let target = &mut self.target;
        let _ = self.window.with_document(|doc| {
            let next = doc.hit_test(pos);
            if *target != next {
                let old = *target;
                if let Some(old) = old {
                    dispatch(doc, EventKind::DragLeave, old, offer, next);
                }
                *target = next;
                if let Some(next) = next {
                    dispatch(doc, EventKind::DragEnter, next, offer, old);
                }
            }
            if let Some(node) = *target {
                accepted = dispatch(doc, EventKind::DragOver, node, offer, None);
            }
        });
        accepted && self.window.is_open()
    }

    #[doc(hidden)]
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub fn is_local(&self) -> bool {
        self.offer
            .payload
            .borrow()
            .as_deref()
            .is_some_and(|p| p.is::<source::Local>())
    }

    /// The Drop callback may supply a fresh IDataObject/pasteboard. Retain
    /// that real object for read and finish rather than a stale enter offer.
    pub fn drop_at(mut self, source: DataObject, pos: Point, mods: Modifiers) -> bool {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if self.is_local() && self.source.native() != source.native() {
            return false;
        }
        self.source = source;
        if !self.over(pos, mods) {
            self.finish(DropOutcome::Dropped { accepted: false });
            return false;
        }
        let result = match self.offer.payload.try_borrow_mut() {
            Ok(mut p) => invoke(|| {
                self.handler
                    .as_mut()
                    .unwrap()
                    .read(&self.source, p.as_deref_mut().unwrap())
            })
            .and_then(|r| r),
            Err(_) => Err(DropError::Data("drop payload is borrowed".into())),
        };
        let value = match result {
            Ok(v) => v,
            Err(e) => {
                report(&e);
                self.finish(DropOutcome::Failed(e));
                return false;
            }
        };
        self.offer.data = Some(Rc::new(value));
        let mut accepted = false;
        if let Some(node) = self.target {
            let _ = self.window.with_document(|doc| {
                // Hooks can run foreign code: revalidate after materializing.
                if doc.hit_test(pos) == Some(node) {
                    accepted = dispatch(doc, EventKind::Drop, node, &self.offer, None);
                }
            });
        }
        if accepted {
            self.target = None;
        }
        self.finish(DropOutcome::Dropped { accepted });
        accepted
    }

    pub fn finish(mut self, outcome: DropOutcome) {
        self.complete(outcome);
    }
    fn complete(&mut self, outcome: DropOutcome) {
        let Some(mut handler) = self.handler.take() else {
            return;
        };
        let offer = &self.offer;
        let _ = self.window.with_document(|doc| {
            if let Some(node) = self.target.take() {
                dispatch(doc, EventKind::DragLeave, node, offer, None);
            }
            #[cfg(feature = "script")]
            if let Some(script) = &doc.script {
                script.clear_drag_transfer(offer.session);
            }
        });
        let payload = self.offer.payload.borrow_mut().take();
        if let Some(payload) = payload {
            let outcome = if self.window.is_open() {
                outcome
            } else {
                DropOutcome::WindowClosed
            };
            if let Err(e) = invoke(|| handler.finish(&self.source, payload, outcome)) {
                report(&e);
            }
        }
        *self.slot.borrow_mut() = Some(handler);
    }
}
impl Drop for NativeDropSession {
    fn drop(&mut self) {
        self.complete(DropOutcome::Aborted);
    }
}
fn dispatch(
    doc: &mut Document,
    kind: EventKind,
    node: NodeId,
    offer: &DragData,
    related: Option<NodeId>,
) -> bool {
    let mut data = offer.clone();
    data.related_target = related;
    let event = Event::new(kind, node).with_data(EventData::Drag(Rc::new(data)));
    doc.dispatch_event(if kind == EventKind::DragLeave {
        event.not_cancelable()
    } else {
        event
    })
}
