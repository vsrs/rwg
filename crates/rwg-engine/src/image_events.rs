//! Only newly styled images and changed sources await a terminal event.
//! A warm cache and an asynchronous completion follow the same path.
use super::*;
use rwg_value::names::ident;

impl DocInner {
    pub(crate) fn source_url(&self, n: NodeId) -> Option<Url> {
        document_assets::resolve_url(
            self.dom.get_attribute(n, ident::SRC)?,
            self.base_url.as_ref(),
        )
    }
}

impl Document {
    pub(crate) fn dispatch_image_events(&mut self) {
        let mut ready = Vec::new();
        let generation = {
            let mut d = self.inner.borrow_mut();
            if !d.initial_ready || d.pending_images.is_empty() {
                return;
            }
            let doc = d.doc_id;
            let d = &mut *d;
            d.pending_images.retain(|&node, src| {
                let Some(raw) = d.dom.get_attribute(node, ident::SRC) else {
                    return false;
                };
                let kind = match src {
                    None if raw.is_empty() => return false,
                    None => EventKind::Error,
                    Some(url) => match host::image_size(url) {
                        None => {
                            // Even an image without a painted box needs a request.
                            host::resolve_image(doc, url.as_str());
                            return true;
                        }
                        Some((0, 0)) => EventKind::Error,
                        Some(_) => EventKind::Load,
                    },
                };
                ready.push((node, src.take(), kind));
                false
            });
            d.lifecycle.generation
        };
        for (node, src, kind) in ready {
            {
                let d = self.inner.borrow();
                // An earlier handler may replace the page, the element or its source.
                if d.lifecycle.generation != generation {
                    break;
                }
                if d.pending_images.contains_key(&node)
                    || !popup::connected(&d.dom, node)
                    || d.source_url(node) != src
                {
                    continue;
                }
            }
            self.dispatch_event(events::Event::new(kind, node).no_bubble().not_cancelable());
        }
    }
}
