//! Copy drags live on the AppKit thread. A marker makes private offers
//! discoverable. Only the actual source view and session can grant access.
use crate::view::RwgView;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, Message, define_class, msg_send};
use objc2_app_kit::{
    NSDragOperation, NSDraggingContext, NSDraggingInfo, NSDraggingItem, NSDraggingSession, NSEvent,
    NSImage, NSPasteboard, NSPasteboardItem, NSPasteboardWriting, NSPasteboardWritingOptions,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use rwg_engine::Window;
use rwg_engine::drag_drop::{
    DataObject, Drag, DragResult, DropError, NativeDropSession,
    source::{DragImage, LocalOffer, Request},
};
use rwg_geom::Point;
use std::cell::{Cell, RefCell};

pub(crate) fn marker() -> &'static NSString {
    objc2_foundation::ns_string!("org.rwg.drag")
}

// A pasteboard item is bound to its original pasteboard. Give the drag
// manager a new writer, forwarding promised formats only when requested.
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "RwgDragWriter"]
    #[ivars = Retained<NSPasteboardItem>]
    struct Writer;

    // SAFETY: NSObject supplies the protocol methods.
    unsafe impl NSObjectProtocol for Writer {}

    // SAFETY: AppKit retains the writer and its original item. Both methods
    // returning objects use the protocol's autoreleased return convention.
    unsafe impl NSPasteboardWriting for Writer {
        #[unsafe(method_id(writableTypesForPasteboard:))]
        fn types(&self, _: &NSPasteboard) -> Retained<NSArray<NSString>> {
            let mut types: Vec<_> = self.ivars().types().iter().collect();
            if !types.iter().any(|t| **t == *marker()) {
                types.push(marker().retain());
            }
            NSArray::from_retained_slice(&types)
        }

        #[unsafe(method(writingOptionsForType:pasteboard:))]
        fn options(&self, _: &NSString, _: &NSPasteboard) -> NSPasteboardWritingOptions {
            NSPasteboardWritingOptions::Promised
        }

        #[unsafe(method_id(pasteboardPropertyListForType:))]
        fn data(&self, ty: &NSString) -> Option<Retained<AnyObject>> {
            if ty == marker() && !self.ivars().types().containsObject(ty) {
                Some(NSString::from_str("1").into())
            } else {
                self.ivars().dataForType(ty).map(Into::into)
            }
        }
    }
);

impl Writer {
    fn for_item(original: Retained<NSPasteboardItem>) -> Retained<Self> {
        let writer = Self::alloc().set_ivars(original);
        // SAFETY: NSObject's default initializer, with the original item retained.
        unsafe { msg_send![super(writer), init] }
    }
}

struct Active {
    view: Retained<RwgView>,
    window: Window,
    sequence: Option<isize>,
    drag: Drag,
    local: Option<LocalOffer>,
    external: bool,
    _data: DataObject,
}

thread_local! {
    static STARTING: Cell<bool> = const { Cell::new(false) };
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

pub(crate) fn busy() -> bool {
    STARTING.get() || ACTIVE.with_borrow(Option::is_some)
}

pub(crate) fn operation(context: NSDraggingContext) -> NSDragOperation {
    if ACTIVE.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|a| a.external || context == NSDraggingContext::WithinApplication)
    }) {
        NSDragOperation::Copy
    } else {
        NSDragOperation::None
    }
}

pub(crate) fn began(session: &NSDraggingSession) {
    let seq = session.draggingSequenceNumber();
    ACTIVE.with_borrow_mut(|slot| {
        if let Some(active) = slot {
            active.sequence = Some(seq);
        }
    });
}

fn local_offer(info: &ProtocolObject<dyn NSDraggingInfo>) -> Option<LocalOffer> {
    let source = info.draggingSource()?;
    let seq = info.draggingSequenceNumber();
    ACTIVE.with_borrow(|slot| {
        let active = slot.as_ref()?;
        let view: &AnyObject = &active.view;
        if active.sequence != Some(seq) || !std::ptr::eq(view, &*source) {
            return None;
        }
        active.local.clone()
    })
}

pub(crate) fn enter(
    window: Window,
    info: &ProtocolObject<dyn NSDraggingInfo>,
) -> Result<NativeDropSession, DropError> {
    let source = DataObject::new(info.draggingPasteboard());
    match local_offer(info) {
        Some(local) => local.enter(window, source),
        None => NativeDropSession::prepare(window, source),
    }
}

pub(crate) fn valid(
    session: &NativeDropSession,
    info: &ProtocolObject<dyn NSDraggingInfo>,
) -> bool {
    !session.is_local() || local_offer(info).is_some()
}

pub(crate) fn ended(session: &NSDraggingSession, op: NSDragOperation) {
    let seq = session.draggingSequenceNumber();
    let active = ACTIVE.with_borrow_mut(|slot| {
        if slot.as_ref()?.sequence == Some(seq) {
            slot.take()
        } else {
            None
        }
    });
    if let Some(a) = active {
        a.drag.complete(if op == NSDragOperation::Copy {
            DragResult::Copy
        } else {
            DragResult::Cancelled
        });
    }
}

pub(crate) fn cancel(window: Window) {
    let active = ACTIVE.with_borrow_mut(|slot| {
        if slot.as_ref()?.window == window {
            slot.take()
        } else {
            None
        }
    });
    if let Some(a) = active {
        a.drag.complete(DragResult::Cancelled);
    }
}

pub(crate) fn start(view: &RwgView, event: &NSEvent, window: Window, mut request: Request) {
    if busy() || !window.is_open() {
        request.drag.complete(DragResult::Cancelled);
        return;
    }
    STARTING.set(true);
    let result = prepare(view, event, window, &mut request);
    STARTING.set(false);
    let (data, local, external, items) = match result {
        Ok(prepared) => prepared,
        Err(error) => {
            request.drag.complete(DragResult::Failed(error));
            return;
        }
    };
    if !window.is_open() || view.window().is_none() || NSEvent::pressedMouseButtons() & 1 == 0 {
        request.drag.complete(DragResult::Cancelled);
        return;
    }
    ACTIVE.set(Some(Active {
        view: view.retain(),
        window,
        sequence: None,
        drag: request.drag,
        local,
        external,
        _data: data,
    }));
    view.beginDraggingSessionWithItems_event_source(&items, event, ProtocolObject::from_ref(view));
}

type Prepared = (
    DataObject,
    Option<LocalOffer>,
    bool,
    Retained<NSArray<NSDraggingItem>>,
);

fn prepare(
    view: &RwgView,
    event: &NSEvent,
    window: Window,
    request: &mut Request,
) -> Result<Prepared, DropError> {
    let (data, local) = request.drag.materialize()?;
    let mut originals: Vec<_> = data
        .native()
        .pasteboardItems()
        .iter()
        .flat_map(|items| items.iter())
        .collect();
    let external = !originals.is_empty();
    if !external {
        if local.is_none() {
            return Err(DropError::Data("empty drag pasteboard".into()));
        }
        originals.push(NSPasteboardItem::new());
    }
    let pointer = view.convertPoint_fromView(event.locationInWindow(), None);
    let (image, offset) = preview(window, request, view.backing_scale()).unwrap_or_else(|| {
        let icon = NSImage::imageNamed(objc2_foundation::ns_string!("NSMultipleDocuments"))
            .unwrap_or_else(|| NSImage::initWithSize(NSImage::alloc(), NSSize::new(16., 16.)));
        (icon, Point::new(0., 0.))
    });
    let size = image.size();
    let hot = |px: f32, limit: f64| f64::from(px).max(0.).min(limit);
    let origin = NSPoint::new(
        pointer.x - hot(offset.x, size.width),
        pointer.y - hot(offset.y, size.height),
    );
    let frame = NSRect::new(origin, size);
    let mut items = Vec::with_capacity(originals.len());
    for original in originals {
        let writer = Writer::for_item(original);
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*writer),
        );
        // SAFETY: NSImage is a supported representation. One visible preview
        // represents the entire file list. AppKit hides items with nil contents.
        unsafe {
            item.setDraggingFrame_contents(
                frame,
                if items.is_empty() { Some(&image) } else { None },
            );
        }
        items.push(item);
    }
    Ok((data, local, external, NSArray::from_retained_slice(&items)))
}

fn preview(window: Window, request: &mut Request, dpi: f32) -> Option<(Retained<NSImage>, Point)> {
    match request.drag.take_image(request.target) {
        DragImage::Element(node) => window
            .with_document(|doc| {
                let rect = doc.viewport_rect_of(node)?;
                let renderer = crate::snapshot::drag_image(doc, node, dpi)?;
                let size = NSSize::new(rect.w.into(), rect.h.into());
                let image =
                    NSImage::initWithCGImage_size(NSImage::alloc(), &*renderer.image()?, size);
                Some((
                    image,
                    Point::new(request.start.x - rect.x, request.start.y - rect.y),
                ))
            })
            .ok()?,
        DragImage::Bitmap(bitmap, offset) => {
            let (w, h) = (bitmap.width, bitmap.height);
            if !(1..=4096).contains(&w)
                || !(1..=4096).contains(&h)
                || bitmap.rgba.len() != (w * h * 4) as usize
            {
                return None;
            }
            let size = NSSize::new(f64::from(w) / f64::from(dpi), f64::from(h) / f64::from(dpi));
            let image = crate::render::bitmap_image(&bitmap)?;
            Some((
                NSImage::initWithCGImage_size(NSImage::alloc(), &image, size),
                Point::new(offset.x / dpi, offset.y / dpi),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_app_kit::{NSPasteboardTypeHTML, NSPasteboardTypeString};

    #[test]
    fn prebuilt_object_forwards_native_representations_without_local_data() {
        let object = DataObject::empty().unwrap();
        object.set_bytes("org.rwg.test", &[0, 7, 255]).unwrap();
        object.set_text("public").unwrap();
        let mut drag = Drag::new()
            .data_object(object)
            .local("private")
            .html("<b>public</b>");
        let (source, local) = drag.materialize().unwrap();
        assert!(local.is_some());
        let item = source.native().pasteboardItems().unwrap().objectAtIndex(0);
        let writer = Writer::for_item(item);
        let board = DataObject::empty().unwrap();
        let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*writer);
        assert!(board.native().writeObjects(&NSArray::from_slice(&[writer])));
        // SAFETY: the standard AppKit type constants.
        let (text, html) = unsafe { (NSPasteboardTypeString, NSPasteboardTypeHTML) };
        let bytes = |ty| board.native().dataForType(ty).unwrap().to_vec();
        assert_eq!(bytes(text), b"public");
        assert_eq!(bytes(html), b"<b>public</b>");
        assert_eq!(bytes(&NSString::from_str("org.rwg.test")), [0, 7, 255]);
        assert_eq!(
            board.native().stringForType(marker()).unwrap().to_string(),
            "1"
        );
    }
}
