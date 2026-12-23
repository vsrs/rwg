//! Outgoing drags. A gesture only collects a request. The platform starts
//! the native session later, with neither a document borrow nor a script frame on the stack.
use super::*;
use crate::events::{MouseButton, MouseData};
use rwg_gfx::DecodedImage;
use std::path::PathBuf;

/// Source-side result when the native session ends.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragResult {
    Copy,
    Cancelled,
    Failed(DropError),
}

type Factory = Box<dyn FnOnce() -> Result<DataObject, DropError>>;

/// One copy offer. Local data stays on this UI thread. Only explicitly
/// supplied native formats can be read by another application.
#[derive(Default)]
#[must_use]
pub struct Drag {
    local: Option<Rc<dyn Any>>,
    preview: Option<Value>,
    factory: Option<Factory>,
    text: Option<String>,
    html: Option<String>,
    files: Option<Vec<PathBuf>>,
    image: Option<DragImage>,
    finish: Option<Box<dyn FnOnce(DragResult)>>,
}

#[doc(hidden)]
pub enum DragImage {
    Element(NodeId),
    Bitmap(DecodedImage, Point),
}

impl Drag {
    #[cfg(feature = "script")]
    pub(crate) fn from_script(options: Value) -> Result<Self, String> {
        let mut drag = Self::new();
        let Value::Map(entries) = options else {
            return Err("expected drag options".into());
        };
        for (key, value) in entries {
            match key.as_str() {
                Some("data") => drag = drag.local(value),
                Some("preview") => drag = drag.preview(value),
                Some("text") => drag = drag.text(value.as_str().ok_or("expected text")?),
                Some("html") => drag = drag.html(value.as_str().ok_or("expected HTML")?),
                Some("files") => {
                    let paths = value
                        .as_array()
                        .ok_or("expected file list")?
                        .iter()
                        .map(|v| v.as_str().ok_or("expected file path"))
                        .collect::<Result<Vec<_>, _>>()?;
                    drag = drag.files(paths);
                }
                Some("image") => {
                    // Value's integer accessors also coerce booleans. A flag
                    // is neither an element ID nor a pixel dimension.
                    let integer = |v: &Value| match v {
                        Value::Int(_) | Value::Int64(_) | Value::Float(_) => v.as_i64(),
                        _ => None,
                    };
                    if let Some(id) = integer(&value).filter(|n| *n > 0) {
                        drag = drag.image(crate::u64_to_node(id as u64));
                    } else {
                        let dimension = |name| {
                            value
                                .get(name)
                                .and_then(integer)
                                .filter(|n| (1..=4096).contains(n))
                                .map(|n| n as u32)
                                .ok_or("invalid drag image size")
                        };
                        let (width, height) = (dimension("width")?, dimension("height")?);
                        let rgba = value
                            .get("rgba")
                            .and_then(Value::as_bytes)
                            .filter(|bytes| bytes.len() == (width * height * 4) as usize)
                            .ok_or("expected RGBA bytes")?
                            .to_vec();
                        let offset = |name| {
                            value.get(name).and_then(Value::as_f64).unwrap_or_default() as f32
                        };
                        drag = drag.bitmap(
                            DecodedImage {
                                width,
                                height,
                                rgba,
                            },
                            Point::new(offset("x"), offset("y")),
                        );
                    }
                }
                _ => return Err(format!("unknown drag option {}", key.to_json())),
            }
        }
        Ok(drag)
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// The receiving event can borrow T via Event::drop_payload. A Value
    /// also becomes dataTransfer.data on drop. No Clone or Send bound.
    pub fn local<T: 'static>(mut self, data: T) -> Self {
        self.local = Some(Rc::new(data));
        self
    }
    /// Lightweight metadata visible to local listeners before drop.
    pub fn preview(mut self, value: Value) -> Self {
        self.preview = Some(value);
        self
    }
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }
    pub fn html(mut self, fragment: impl Into<String>) -> Self {
        self.html = Some(fragment.into());
        self
    }
    pub fn files(mut self, paths: impl IntoIterator<Item = impl Into<PathBuf>>) -> Self {
        self.files = Some(paths.into_iter().map(Into::into).collect());
        self
    }
    /// Supply a native data object. On Windows this goes directly to OLE
    /// and should support SetData for the Shell drag image. On macOS
    /// use a dedicated pasteboard. AppKit requests its formats on demand.
    pub fn data_object(self, object: DataObject) -> Self {
        self.data_object_factory(move || Ok(object))
    }
    /// Build the native object once, outside the input handler. Any text,
    /// HTML or file formats requested above are added to this object.
    pub fn data_object_factory(
        mut self,
        factory: impl FnOnce() -> Result<DataObject, DropError> + 'static,
    ) -> Self {
        self.factory = Some(Box::new(factory));
        self
    }
    /// Paint this element and its children on a transparent drag image.
    pub fn image(mut self, node: NodeId) -> Self {
        self.image = Some(DragImage::Element(node));
        self
    }
    /// Supply straight RGBA pixels and the pointer offset in image pixels.
    pub fn bitmap(mut self, image: DecodedImage, offset: Point) -> Self {
        self.image = Some(DragImage::Bitmap(image, offset));
        self
    }
    pub fn on_finish(mut self, f: impl FnOnce(DragResult) + 'static) -> Self {
        self.finish = Some(Box::new(f));
        self
    }

    #[doc(hidden)]
    pub fn take_image(&mut self, target: NodeId) -> DragImage {
        self.image.take().unwrap_or(DragImage::Element(target))
    }

    #[doc(hidden)]
    pub fn materialize(&mut self) -> Result<(DataObject, Option<LocalOffer>), DropError> {
        let object = match self.factory.take() {
            Some(create) => invoke(create)??,
            None => DataObject::empty()?,
        };
        if let Some(text) = &self.text {
            object.set_text(text)?;
        }
        if let Some(html) = &self.html {
            object.set_html(html)?;
        }
        if let Some(files) = &self.files {
            object.set_files(files)?;
        }
        let local = self.local.take().map(|payload| LocalOffer {
            payload,
            preview: self.preview.take().unwrap_or(Value::Undefined),
        });
        Ok((object, local))
    }

    #[doc(hidden)]
    pub fn complete(mut self, result: DragResult) {
        if let Some(finish) = self.finish.take()
            && let Err(error) = invoke(|| finish(result))
        {
            report(&error);
        }
    }
}

// One short-lived receiving session per enter. A leave releases only that
// session's reference, so the same drag can enter another window.
pub(super) struct Local(pub Rc<dyn Any>);
#[doc(hidden)]
#[derive(Clone)]
pub struct LocalOffer {
    payload: Rc<dyn Any>,
    preview: Value,
}
struct LocalHandler(LocalOffer);
impl DropHandler for LocalHandler {
    type Payload = Local;
    fn prepare(&mut self, _: &DataObject) -> Result<Local, DropError> {
        Ok(Local(self.0.payload.clone()))
    }
    fn preview(&self, _: &Local) -> Value {
        self.0.preview.clone()
    }
    fn read(&mut self, _: &DataObject, local: &mut Local) -> Result<Value, DropError> {
        Ok(local
            .0
            .downcast_ref::<Value>()
            .cloned()
            .unwrap_or(Value::Undefined))
    }
    fn finish(&mut self, _: &DataObject, _: Local, _: DropOutcome) {}
}
impl LocalOffer {
    #[doc(hidden)]
    pub fn enter(self, window: Window, source: DataObject) -> Result<NativeDropSession, DropError> {
        let slot = Rc::new(RefCell::new(Some(erase(LocalHandler(self)))));
        NativeDropSession::prepare_with(window, source, slot)
    }
}

struct Gesture {
    owner: Window,
    request: Option<Drag>,
}
thread_local! {
    static GESTURE: RefCell<Option<Gesture>> = const { RefCell::new(None) };
}
impl Window {
    /// Queue a drag during dragrequest or a primary-button mousemove in this
    /// window. Only one request per gesture. Errors here are synchronous.
    pub fn perform_drag(self, drag: Drag) -> Result<(), DropError> {
        if drag.local.is_none()
            && drag.factory.is_none()
            && drag.text.is_none()
            && drag.html.is_none()
            && drag.files.is_none()
        {
            return Err(DropError::Data("empty drag".into()));
        }
        GESTURE.with_borrow_mut(|slot| {
            let gesture = slot
                .as_mut()
                .filter(|g| g.owner == self && g.request.is_none())
                .ok_or(DropError::Rejected)?;
            gesture.request = Some(drag);
            Ok(())
        })
    }
}

/// A request handed to the native host after input dispatch.
#[doc(hidden)]
pub struct Request {
    pub target: NodeId,
    pub start: Point,
    pub drag: Drag,
}

impl Document {
    /// Host input entry point for primary-button moves, in DIPs.
    #[doc(hidden)]
    pub fn drag_pointer_moved(
        &mut self,
        owner: Window,
        pos: Point,
        mods: Modifiers,
        buttons: u8,
        threshold: Point,
    ) -> (bool, Option<Request>) {
        let Some((target, _, start, _)) = self.interaction.last_press.filter(|(t, ..)| {
            self.interaction.press_target == Some(*t) && self.inner.borrow().dom.get(*t).is_some()
        }) else {
            return (self.pointer_moved(pos, mods, buttons), None);
        };
        if GESTURE.with_borrow(Option::is_some) {
            return (self.pointer_moved(pos, mods, buttons), None);
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                GESTURE.take();
            }
        }
        let guard = Reset;
        GESTURE.set(Some(Gesture {
            owner,
            request: None,
        }));
        let crossed =
            (pos.x - start.x).abs() >= threshold.x || (pos.y - start.y).abs() >= threshold.y;
        let veto = if crossed && !self.interaction.drag_requested {
            self.interaction.drag_requested = true;
            let mouse = MouseData {
                pos,
                button: MouseButton::Left,
                buttons,
                mods,
                detail: 1,
            };
            self.dispatch_event(
                Event::new(EventKind::DragRequest, target)
                    .with_data(EventData::DragRequest { start, mouse }),
            )
        } else {
            false
        };
        if !veto && GESTURE.with_borrow(|g| g.as_ref().unwrap().request.is_none()) {
            self.pointer_moved(pos, mods, buttons);
        }
        let drag = GESTURE.take().and_then(|g| g.request);
        drop(guard);
        if veto {
            if let Some(drag) = drag {
                drag.complete(DragResult::Cancelled);
            }
            return (self.pointer_moved(pos, mods, buttons), None);
        }
        let Some(drag) = drag else {
            return (self.needs_pump(), None);
        };
        self.cancel_drag_press();
        self.pointer_left();
        (
            true,
            Some(Request {
                target,
                start,
                drag,
            }),
        )
    }

    #[doc(hidden)]
    pub fn cancel_drag_press(&mut self) {
        if self.interaction.press_target.is_none() && self.interaction.active.is_none() {
            return;
        }
        // A handler may have removed the source while preparing the drag.
        self.prune_interaction();
        self.interaction.press_target = None;
        self.interaction.split_press = None;
        self.interaction.last_press = None;
        self.clear_active_press();
        if let Some(pc) = self.pointer_capture_element() {
            self.release_pointer_capture(pc);
        }
    }
}
