//! `EngineHost` - implements `rwg_script::BindingHost` over the shared
//! [`DocInner`], the bridge between the QuickJS runtime (`rwg-script`,
//! ADR-0021) and the engine.
//!
//! It holds the same `Rc<RefCell<DocInner>>` and `dirty_flag` as [`Document`]
//! (ADR-0008): DOM reads / writes, `querySelector`, computed style and box
//! metrics, `<style>` collection, and event-listener registration all go
//! through here, and every write flips `dirty_flag` so the next
//! [`Document::pump`] reconciles. Script listeners are fired from the engine's
//! unified `dispatch_event` walk (ADR-0030), so a JS `el.on("click", ...)` and a
//! native listener see the same capture / target / bubble order.
//!
//! Rule: this never holds the `DocInner` borrow across a call back into JS.

use super::*;
use rwg_value::names::ident;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rwg_script::BindingHost;
use rwg_value::Value;

use crate::{DocInner, node_to_u64, u64_to_node};

mod metrics;

pub struct EngineHost {
    inner: Rc<RefCell<DocInner>>,
    dirty: Rc<Cell<bool>>,
}

impl EngineHost {
    pub fn new(inner: Rc<RefCell<DocInner>>, dirty: Rc<Cell<bool>>) -> Self {
        EngineHost { inner, dirty }
    }

    #[cfg(feature = "system-dialogs")]
    fn select_system_dialog(
        &mut self,
        kind: crate::system_dialogs::FileDialogKind,
        options: &Value,
        token: Option<u64>,
    ) -> Result<Value, String> {
        use crate::system_dialogs::{FileDialogOptions, SystemDialogError};
        let options = FileDialogOptions::from_script(options, kind).map_err(|e| e.to_string())?;
        let multiple = options.multiple;
        let (id, generation) = {
            let d = self.inner.borrow();
            if d.lifecycle.unloaded {
                return Err(SystemDialogError::Aborted.to_string());
            }
            (d.doc_id, d.lifecycle.generation)
        };
        let owner =
            crate::window::window_of(id).ok_or_else(|| SystemDialogError::NotReady.to_string())?;
        if let Some(token) = token {
            let complete = move |result| {
                let result = crate::system_dialogs::to_script(result, multiple, kind)
                    .map_err(|e| e.to_string());
                owner.post(move |doc| {
                    let current = {
                        let d = doc.inner.borrow();
                        d.lifecycle.generation == generation && !d.lifecycle.unloaded
                    };
                    if current && let Some(script) = &doc.script {
                        script.complete_file_dialog(token, result);
                        doc.dirty_flag.set(true);
                    }
                });
            };
            crate::system_dialogs::asynchronous(owner, kind, options, Box::new(complete));
            Ok(Value::Null)
        } else {
            let result = crate::system_dialogs::sync(owner, kind, options);
            crate::system_dialogs::to_script(result, multiple, kind).map_err(|e| e.to_string())
        }
    }

    /// Where a search starts: `0` is `document.querySelector`, the whole
    /// document (ADR-0161).
    fn scope_node(&self, scope: u64) -> rwg_dom::NodeId {
        if scope == 0 {
            self.inner.borrow().root
        } else {
            u64_to_node(scope)
        }
    }
}

impl BindingHost for EngineHost {
    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    fn perform_drag(&mut self, options: Value, token: u64) -> Result<(), String> {
        use crate::drag_drop::{Drag, DragResult};
        let (id, generation) = {
            let d = self.inner.borrow();
            (d.doc_id, d.lifecycle.generation)
        };
        let owner = crate::window::window_of(id).ok_or("no drag source window")?;
        let drag = Drag::from_script(options)?.on_finish(move |result| {
            owner.post(move |doc| {
                let current = {
                    let d = doc.inner.borrow();
                    d.lifecycle.generation == generation && !d.lifecycle.unloaded
                };
                if current && let Some(script) = &doc.script {
                    script.complete_drag(
                        token,
                        match result {
                            DragResult::Copy => Ok("copy"),
                            DragResult::Cancelled => Ok("none"),
                            DragResult::Failed(e) => Err(e.to_string()),
                        },
                    );
                    doc.dirty_flag.set(true);
                }
            });
        });
        owner.perform_drag(drag).map_err(|e| e.to_string())
    }
    #[cfg(feature = "vtree")]
    fn tree_command(
        &mut self,
        node: u64,
        token: &str,
        op: &str,
        data: Value,
    ) -> Result<Value, String> {
        crate::tree::source::script::command(
            &mut self.inner.borrow_mut(),
            u64_to_node(node),
            token,
            op,
            data,
        )
    }
    #[cfg(feature = "table")]
    fn table_command(
        &mut self,
        node: u64,
        token: &str,
        op: &str,
        data: Value,
    ) -> Result<Value, String> {
        crate::table::script::command(
            &mut self.inner.borrow_mut(),
            u64_to_node(node),
            token,
            op,
            data,
        )
    }
    fn resolve_module(&self, base: &str, specifier: &str) -> Result<String, String> {
        if let Ok(url) = Url::parse(specifier) {
            return Ok(url.to_string());
        }
        if !specifier.starts_with("./")
            && !specifier.starts_with("../")
            && !specifier.starts_with('/')
        {
            return Err(format!(
                "bare module specifier is not supported: {specifier}"
            ));
        }
        Url::parse(base)
            .and_then(|base| base.join(specifier))
            .map(|url| url.to_string())
            .map_err(|e| e.to_string())
    }
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &mut self,
        save: bool,
        options: &Value,
        token: Option<u64>,
    ) -> Result<Value, String> {
        use crate::system_dialogs::FileDialogKind;
        self.select_system_dialog(
            if save {
                FileDialogKind::Save
            } else {
                FileDialogKind::Open
            },
            options,
            token,
        )
    }
    #[cfg(feature = "system-dialogs")]
    fn folder_dialog(&mut self, options: &Value, token: Option<u64>) -> Result<Value, String> {
        self.select_system_dialog(
            crate::system_dialogs::FileDialogKind::Folder,
            options,
            token,
        )
    }
    fn selector_error(&mut self, sel: &str) -> Option<String> {
        rwg_dom::try_compile_selectors(sel)
            .err()
            .map(|e| e.to_string())
    }

    fn query_selector(&mut self, scope: u64, sel: &str) -> u64 {
        let root = self.scope_node(scope);
        let d = self.inner.borrow();
        match rwg_dom::compile_selectors(sel) {
            Some(list) => d
                .dom
                .query_selector(root, &list)
                .map(node_to_u64)
                .unwrap_or(0),
            None => 0,
        }
    }

    fn query_selector_all(&mut self, scope: u64, sel: &str) -> Vec<u64> {
        let root = self.scope_node(scope);
        let d = self.inner.borrow();
        match rwg_dom::compile_selectors(sel) {
            Some(list) => d
                .dom
                .query_selector_all(root, &list)
                .into_iter()
                .map(node_to_u64)
                .collect(),
            None => Vec::new(),
        }
    }

    fn closest(&mut self, node: u64, sel: &str) -> u64 {
        let d = self.inner.borrow();
        match rwg_dom::compile_selectors(sel) {
            Some(list) => d
                .dom
                .closest(u64_to_node(node), &list)
                .map(node_to_u64)
                .unwrap_or(0),
            None => 0,
        }
    }

    fn matches(&mut self, node: u64, sel: &str) -> bool {
        let d = self.inner.borrow();
        match rwg_dom::compile_selectors(sel) {
            Some(list) => d.dom.matches(u64_to_node(node), &list),
            None => false,
        }
    }

    fn close_popup(&mut self, node: u64) -> bool {
        self.inner
            .borrow_mut()
            .close_popup_logical(u64_to_node(node))
    }

    fn document_ready(&mut self) -> bool {
        self.inner.borrow().initial_ready
    }
    fn document_ready_state(&mut self) -> &'static str {
        self.inner.borrow().lifecycle.ready_state()
    }
    fn event_name(&mut self, name: &str) -> String {
        match EventKind::parse(name) {
            Some(kind) => kind.as_str().to_string(),
            None => name.to_string(),
        }
    }

    fn document_title(&mut self) -> String {
        self.inner.borrow_mut().title().unwrap_or_default()
    }

    fn set_document_title(&mut self, title: &str) {
        self.inner.borrow_mut().set_title(title);
    }

    fn tag_name(&mut self, node: u64) -> Option<String> {
        let d = self.inner.borrow();
        d.dom
            .get(u64_to_node(node))?
            .as_element()
            .map(|e| e.name.to_string())
    }

    fn node_alive(&mut self, node: u64) -> bool {
        self.inner.borrow().dom.get(u64_to_node(node)).is_some()
    }

    fn attr_names(&mut self, node: u64) -> Vec<String> {
        let d = self.inner.borrow();
        d.dom
            .get(u64_to_node(node))
            .and_then(|n| n.as_element())
            .map(|e| e.attributes.iter().map(|(k, _)| k.to_string()).collect())
            .unwrap_or_default()
    }

    fn attrs(&mut self, node: u64) -> Vec<(String, String)> {
        let d = self.inner.borrow();
        d.dom
            .get(u64_to_node(node))
            .and_then(|n| n.as_element())
            .map(|e| {
                e.attributes
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn visit_attr_names(&mut self, node: u64, read: &mut dyn FnMut(&str)) {
        let d = self.inner.borrow();
        if let Some(el) = d.dom.get(u64_to_node(node)).and_then(|n| n.as_element()) {
            for (name, _) in &el.attributes {
                read(name);
            }
        }
    }

    fn get_attr(&mut self, node: u64, name: &str) -> Option<String> {
        let d = self.inner.borrow();
        d.dom
            .get_attribute(u64_to_node(node), name)
            .map(str::to_owned)
    }

    fn with_attr(&mut self, node: u64, name: &str, read: &mut dyn FnMut(Option<&str>)) {
        let d = self.inner.borrow();
        read(d.dom.get_attribute(u64_to_node(node), name));
    }

    fn set_attr(&mut self, node: u64, name: &str, value: &str) {
        self.inner
            .borrow_mut()
            .el_set_attr(u64_to_node(node), name, value);
    }

    fn remove_attr(&mut self, node: u64, name: &str) {
        self.inner
            .borrow_mut()
            .el_remove_attr(u64_to_node(node), name);
    }

    fn class_list(&mut self, node: u64) -> Vec<String> {
        let d = self.inner.borrow();
        d.dom
            .get(u64_to_node(node))
            .and_then(|n| n.as_element())
            .map(|e| e.classes.iter().map(|c| c.to_string()).collect())
            .unwrap_or_default()
    }

    fn set_class(&mut self, node: u64, class: &str, on: bool) {
        self.inner
            .borrow_mut()
            .el_set_class(u64_to_node(node), class, on);
    }

    fn set_state(&mut self, node: u64, name: &str, on: bool) {
        self.inner
            .borrow_mut()
            .el_set_state(u64_to_node(node), rwg_dom::State::parse(name), on);
    }

    fn has_state(&mut self, node: u64, name: &str) -> bool {
        self.inner
            .borrow()
            .dom
            .in_state(u64_to_node(node), &rwg_dom::State::parse(name))
    }

    fn set_disabled_scope(&mut self, node: u64, on: bool) {
        self.inner
            .borrow_mut()
            .dom
            .set_disabled_scope(u64_to_node(node), on);
    }

    fn disabled_scope(&mut self, node: u64) -> bool {
        self.inner.borrow().dom.is_disabled_scope(u64_to_node(node))
    }

    fn set_control_target(&mut self, host: u64, target: u64) -> bool {
        let target = (target != 0).then(|| u64_to_node(target));
        self.inner
            .borrow_mut()
            .dom
            .set_control_target(u64_to_node(host), target)
    }

    fn control_target(&mut self, host: u64) -> u64 {
        self.inner
            .borrow()
            .dom
            .control_target(u64_to_node(host))
            .map_or(0, node_to_u64)
    }

    fn text_content(&mut self, node: u64) -> String {
        self.inner.borrow().dom.text_content(u64_to_node(node))
    }

    fn set_text_content(&mut self, node: u64, text: &str) {
        self.inner
            .borrow_mut()
            .el_set_text_content(u64_to_node(node), text);
    }

    fn set_inner_html(&mut self, node: u64, html: &str) {
        self.inner
            .borrow_mut()
            .el_replace_children_with_html(u64_to_node(node), html);
    }

    fn get_inner_html(&mut self, node: u64) -> String {
        self.inner.borrow().dom.inner_html(u64_to_node(node))
    }

    fn get_outer_html(&mut self, node: u64) -> String {
        self.inner.borrow().dom.outer_html(u64_to_node(node))
    }

    fn parent(&mut self, node: u64) -> u64 {
        self.inner
            .borrow()
            .dom
            .parent(u64_to_node(node))
            .map(node_to_u64)
            .unwrap_or(0)
    }

    fn children(&mut self, node: u64) -> Vec<u64> {
        let d = self.inner.borrow();
        d.dom
            .children(u64_to_node(node))
            .filter(|&c| d.dom.node(c).is_element())
            .map(node_to_u64)
            .collect()
    }

    fn child_nodes(&mut self, node: u64) -> Vec<u64> {
        let d = self.inner.borrow();
        d.dom.children(u64_to_node(node)).map(node_to_u64).collect()
    }

    fn patch_leaf(&mut self, parent: u64, text: Option<String>) -> bool {
        let mut d = self.inner.borrow_mut();
        let parent = u64_to_node(parent);
        let Some(node) = d.dom.get(parent) else {
            return false;
        };
        if node.first_child.is_none() {
            if let Some(text) = text {
                let child = d.dom.create_text(text);
                d.el_append_child(parent, child);
            }
            return true;
        }
        let Some(text) = text else {
            return false;
        };
        let Some(child) = d.only_text_child(parent) else {
            return false;
        };
        d.el_set_text_node(child, text);
        true
    }

    fn first_element_child(&mut self, node: u64) -> u64 {
        let d = self.inner.borrow();
        d.dom
            .child_elements(u64_to_node(node))
            .next()
            .map_or(0, node_to_u64)
    }

    fn append_child(&mut self, parent: u64, child: u64) {
        self.inner
            .borrow_mut()
            .el_append_child(u64_to_node(parent), u64_to_node(child));
    }

    fn insert_before(&mut self, parent: u64, child: u64, reference: u64) {
        let r = (reference != 0).then(|| u64_to_node(reference));
        self.inner
            .borrow_mut()
            .el_insert_before(u64_to_node(parent), u64_to_node(child), r);
    }

    fn remove_node(&mut self, node: u64) {
        self.inner.borrow_mut().el_remove_node(u64_to_node(node));
    }

    fn create_element(&mut self, tag: &str) -> u64 {
        node_to_u64(self.inner.borrow_mut().dom.create_element(tag))
    }

    fn bind_jsx_component(&mut self, node: u64) {
        let mut d = self.inner.borrow_mut();
        let node = u64_to_node(node);
        if d.dom.get(node).is_some_and(|n| n.is_element()) {
            d.jsx_components.insert(node);
            d.dom.mark_restyle_subtree(node);
            self.dirty.set(true);
        }
    }

    fn create_text(&mut self, text: &str) -> u64 {
        node_to_u64(self.inner.borrow_mut().dom.create_text(text))
    }

    fn set_node_text(&mut self, node: u64, text: &str) {
        self.inner
            .borrow_mut()
            .el_set_text_node(u64_to_node(node), text);
    }

    fn document_element(&mut self) -> u64 {
        let d = self.inner.borrow();
        d.dom
            .children(d.root)
            .find(|&c| {
                d.dom
                    .node(c)
                    .as_element()
                    .is_some_and(|e| e.name == ident::HTML)
            })
            .map_or(0, node_to_u64)
    }

    fn document_node(&mut self) -> u64 {
        node_to_u64(self.inner.borrow().root)
    }

    fn element_by_id(&mut self, id: &str) -> u64 {
        self.inner
            .borrow()
            .dom
            .element_by_id(id)
            .map(node_to_u64)
            .unwrap_or(0)
    }

    fn request_modal(&mut self, node: u64, options: &Value) {
        self.inner
            .borrow_mut()
            .pending_modal
            .push((u64_to_node(node), options.clone()));
    }

    fn focus(&mut self, node: u64, on: bool) {
        let n = u64_to_node(node);
        self.inner
            .borrow_mut()
            .deferred
            .push(crate::behavior::DeferredAction {
                is_default_action: false,
                run: Box::new(move |doc: &mut crate::Document| {
                    let focusable = {
                        let d = doc.inner.borrow();
                        d.dom.get(n).is_some()
                            && crate::events::is_focusable(&d.dom, n)
                            && !d.is_inert(n)
                    };
                    if on && focusable {
                        let ring = doc.interaction.keyboard_last;
                        doc.set_focus(Some(n), ring);
                    } else if !on && doc.interaction.focus == Some(n) {
                        doc.set_focus(None, false);
                    }
                }),
            });
    }

    fn active_element(&mut self) -> u64 {
        let d = self.inner.borrow();
        node_to_u64(d.focused.unwrap_or_else(|| d.body()))
    }

    fn watch_mutations(&mut self, watch: Vec<(u64, bool)>) {
        let mut d = self.inner.borrow_mut();
        d.mutation_watch = watch
            .into_iter()
            .map(|(n, subtree)| (u64_to_node(n), subtree))
            .filter(|&(n, _)| d.dom.get(n).is_some())
            .collect();
    }

    fn take_mutations(&mut self) -> rwg_value::Value {
        self.inner
            .borrow_mut()
            .take_mutation_values()
            .unwrap_or(rwg_value::Value::Array(Vec::new()))
    }

    fn watch_resize(&mut self, nodes: Vec<u64>, fresh: u64) {
        let mut d = self.inner.borrow_mut();
        let fresh = u64_to_node(fresh);
        let old = std::mem::take(&mut d.resize_watch);
        d.resize_watch = nodes
            .into_iter()
            .map(u64_to_node)
            .filter(|&n| d.dom.get(n).is_some())
            .map(|n| {
                let last = old.iter().find(|w| w.0 == n).and_then(|w| w.1);
                (n, if n == fresh { None } else { last })
            })
            .collect();
    }

    fn body_element(&mut self) -> u64 {
        node_to_u64(self.inner.borrow().body())
    }

    fn get_property(&mut self, node: u64, name: &str) -> Option<Value> {
        self.inner
            .borrow_mut()
            .behavior_get_property(u64_to_node(node), name)
    }

    fn set_property(&mut self, node: u64, name: &str, value: &Value) -> Option<Result<(), String>> {
        self.inner
            .borrow_mut()
            .behavior_set_property(u64_to_node(node), name, value)
    }

    fn invoke(&mut self, node: u64, method: &str, args: &[Value]) -> Option<Result<Value, String>> {
        self.inner
            .borrow_mut()
            .behavior_invoke(u64_to_node(node), method, args)
    }

    fn dispatch_event(
        &mut self,
        node: u64,
        ty: &str,
        bubbles: bool,
        cancelable: bool,
        detail_json: &str,
    ) {
        // A full capture/target/bubble walk needs `&mut Document`; from here we
        // only reach `DocInner`. Queue it as a deferred action - it runs on the
        // next `Document::drain_deferred` (the next event cycle, avoiding
        // re-entering dispatch).
        let (ty, detail) = (ty.to_owned(), detail_json.to_owned());
        self.inner
            .borrow_mut()
            .deferred
            .push(crate::behavior::DeferredAction {
                is_default_action: false,
                run: Box::new(move |doc: &mut crate::Document| {
                    doc.dispatch_custom_event(node, &ty, bubbles, cancelable, &detail);
                }),
            });
        self.dirty.set(true);
    }

    fn start_view_transition(
        &mut self,
        node: u64,
        effect: &str,
        duration_ms: f64,
        ease: &str,
    ) -> bool {
        let Some(effect) = crate::view_transition::Effect::parse(effect) else {
            return false;
        };
        let opts = crate::view_transition::ViewTransitionOptions {
            effect,
            duration: duration_ms.max(0.0) as f32,
            easing: rwg_css::transition::Easing::parse(ease)
                .unwrap_or(rwg_css::transition::Easing::EASE),
        };
        let mut d = self.inner.borrow_mut();
        let node = if node == 0 {
            d.body()
        } else {
            u64_to_node(node)
        };
        d.start_view_transition(node, opts)
    }

    fn timer_add(&mut self, delay_ms: f64, repeat: bool) -> u64 {
        let mut d = self.inner.borrow_mut();
        let now = d.animations.now_or_clock();
        self.dirty.set(true);
        d.animations.timers.add(now, delay_ms, repeat)
    }

    fn timer_clear(&mut self, id: u64) {
        self.inner.borrow_mut().animations.timers.clear(id);
    }

    fn request_frame(&mut self) {
        self.inner.borrow_mut().animations.timers.frame_requested = true;
        self.dirty.set(true);
    }

    fn client_rect(&mut self, node: u64) -> Option<[f64; 4]> {
        let b = self.inner.borrow().viewport_rect_of(u64_to_node(node))?;
        Some([b.x as f64, b.y as f64, b.w as f64, b.h as f64])
    }

    fn dom_metric(&mut self, node: u64, name: &str) -> f64 {
        self.inner.borrow().dom_metric(node, name)
    }

    fn related_element(&mut self, node: u64, name: &str) -> u64 {
        self.inner
            .borrow()
            .related_element(u64_to_node(node), name)
            .map_or(0, node_to_u64)
    }

    fn element_from_point(&mut self, x: f64, y: f64) -> u64 {
        let d = self.inner.borrow();
        let p = rwg_geom::Point::new(x as f32, y as f32);
        if !p.is_finite() || p.x < 0. || p.y < 0. || p.x >= d.viewport.w || p.y >= d.viewport.h {
            return 0;
        }
        d.hit_viewport(p)
            .and_then(|n| {
                std::iter::once(n)
                    .chain(d.dom.ancestors(n))
                    .find(|&id| d.dom.node(id).is_element())
            })
            .map_or(0, node_to_u64)
    }

    fn source_url(&mut self, node: u64) -> String {
        let d = self.inner.borrow();
        if node == 0 {
            return d
                .base_url
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default();
        }
        d.source_url(u64_to_node(node))
            .map(String::from)
            .unwrap_or_default()
    }

    fn computed_style(&mut self, node: u64, name: &str) -> Option<String> {
        let d = self.inner.borrow();
        let n = u64_to_node(node);
        crate::computed::value(d.styles.get(&n)?, d.layout.get(n), name)
    }

    fn scroll_pos(&mut self, node: u64) -> (f64, f64) {
        let d = self.inner.borrow();
        let n = d.script_scroller(node);
        let p = d.scroll_at(n);
        (p.x as f64, p.y as f64)
    }

    fn scroll(&mut self, node: u64, x: f64, y: f64, by: bool, behavior: &str) {
        let mut d = self.inner.borrow_mut();
        let n = d.script_scroller(node);
        let cur = d.scroll_at(n);
        let (dx, dy) = if by {
            (x as f32, y as f32)
        } else {
            (x as f32 - cur.x, y as f32 - cur.y)
        };
        let smooth = match behavior {
            "smooth" => true,
            "instant" => false,
            _ => d.scrolls_smoothly(n),
        };
        if smooth {
            d.smooth_scroll_by(n, dx, dy, crate::animation::SMOOTH_SCROLL_MS);
        } else {
            d.animations.scrolls.remove(&n);
            d.write_scroll(n, rwg_geom::Point::new(cur.x + dx, cur.y + dy));
        }
        self.dirty.set(true);
    }

    fn scroll_into_view(&mut self, node: u64, behavior: &str) {
        let target = u64_to_node(node);
        let smooth = match behavior {
            "smooth" => Some(true),
            "instant" => Some(false),
            _ => None,
        };
        // the chain walk lives on `Document`: run it once this turn unwinds
        self.inner
            .borrow_mut()
            .deferred
            .push(crate::behavior::DeferredAction {
                is_default_action: false,
                run: Box::new(move |doc: &mut crate::Document| {
                    doc.scroll_into_view_as(target, smooth)
                }),
            });
        self.dirty.set(true);
    }

    fn animate(&mut self, node: u64, anim: &rwg_script::ScriptAnimation) -> u64 {
        use rwg_css::animation as css;
        let n = u64_to_node(node);
        // keyframes: offsets missing in between spread evenly, the ends
        // default to 0 and 1 (Web Animations)
        let len = anim.decls.len();
        if len == 0 {
            return 0;
        }
        let mut offs: Vec<Option<f32>> = (0..len)
            .map(|i| {
                anim.offsets
                    .get(i)
                    .copied()
                    .filter(|o| o.is_finite())
                    .map(|o| o.clamp(0.0, 1.0) as f32)
            })
            .collect();
        if len == 1 {
            offs[0] = offs[0].or(Some(1.0));
        } else {
            offs[0] = offs[0].or(Some(0.0));
            offs[len - 1] = offs[len - 1].or(Some(1.0));
        }
        let mut i = 0;
        while i < len {
            if offs[i].is_some() {
                i += 1;
                continue;
            }
            let a = i - 1;
            let mut b = i;
            while offs[b].is_none() {
                b += 1;
            }
            let (oa, ob) = (offs[a].unwrap(), offs[b].unwrap());
            for (k, o) in offs.iter_mut().enumerate().take(b).skip(i) {
                *o = Some(oa + (ob - oa) * (k - a) as f32 / (b - a) as f32);
            }
            i = b;
        }
        let mut frames: Vec<css::Keyframe> = (0..len)
            .map(|i| css::Keyframe {
                offset: offs[i].unwrap(),
                decls: rwg_css::parser::parse_inline_style(&anim.decls[i])
                    .into_iter()
                    .filter(|d| !d.setter.is_animation())
                    .collect(),
                timing: anim
                    .easings
                    .get(i)
                    .filter(|e| !e.is_empty())
                    .and_then(|e| rwg_css::transition::Easing::parse(e)),
            })
            .collect();
        frames.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let params = crate::animation::ScriptAnimParams {
            duration: anim.duration.max(0.0) as f32,
            delay: anim.delay as f32,
            easing: rwg_css::transition::Easing::parse(&anim.easing)
                .unwrap_or(rwg_css::transition::Easing::Linear),
            iterations: if anim.iterations.is_nan() {
                1.0
            } else {
                anim.iterations.max(0.0) as f32
            },
            direction: css::parse_direction_list(&anim.direction)
                .and_then(|v| v.into_iter().next())
                .unwrap_or(css::AnimationDirection::Normal),
            // `auto` (the default) is `none` for an `el.animate()` effect
            fill: css::parse_fill_list(&anim.fill)
                .and_then(|v| v.into_iter().next())
                .unwrap_or(css::FillMode::None),
        };
        self.dirty.set(true);
        self.inner
            .borrow_mut()
            .script_animate(n, css::Keyframes { frames }, params)
    }

    fn animation_control(&mut self, id: u64, op: &str) {
        if self.inner.borrow_mut().script_animation_control(id, op) {
            self.dirty.set(true);
        }
    }

    fn request_update(&mut self) {
        self.dirty.set(true);
    }
}

impl Document {
    // --- scripting (feature = "script") ----------------------

    /// Enable the QuickJS runtime. Idempotent.
    #[cfg(feature = "script")]
    pub fn enable_script(&mut self) -> ScriptResult<()> {
        if self.script.is_some() {
            return Ok(());
        }
        let host = script_host::EngineHost::new(self.inner.clone(), self.dirty_flag.clone());
        let engine = rwg_script::ScriptEngine::new_with_diagnostics(
            Rc::new(RefCell::new(host)),
            self.diagnostics.clone(),
        )?;
        #[cfg(feature = "native-modules")]
        engine.bind_native_document(self.inner.borrow().doc_id)?;
        self.script = Some(engine);
        // the host's exposed functions, all of them (ADR-0213)
        self.host_exposed = 0;
        self.install_host_exposed();
        // Preserve namespace construction order when reinstalling callbacks.
        let own = self.own_exposed.clone();
        for (path, f) in own {
            self.install_local_exposed(&path, f)?;
        }
        // behaviors attached before the runtime started: their methods
        // (ADR-0132)
        let seeds: Vec<(u64, Vec<String>)> = {
            let d = self.inner.borrow();
            d.behaviors
                .keys()
                .map(|&n| (node_to_u64(n), d.native_methods(n)))
                .filter(|(_, names)| !names.is_empty())
                .collect()
        };
        self.send_native_methods(seeds);
        Ok(())
    }

    /// Hand JS each node's current native methods (ADR-0132).
    #[cfg(feature = "script")]
    pub(crate) fn send_native_methods(&self, methods: Vec<(u64, Vec<String>)>) {
        let Some(s) = &self.script else { return };
        for (n, names) in methods {
            if let Err(e) = s.set_native_methods(n, names) {
                self.diagnostics.emit(Diagnostic::new(
                    DiagnosticLevel::Error,
                    "engine.script",
                    format!("native methods: {e}"),
                ));
            }
        }
    }

    /// The functions the host exposed since this runtime last looked
    /// ([`crate::host::expose`], ADR-0213), but not at a path the document
    /// exposed itself.
    #[cfg(feature = "script")]
    pub(crate) fn install_host_exposed(&mut self) {
        let Some(s) = &self.script else { return };
        let count = crate::host::exposed_count();
        if count == self.host_exposed {
            return;
        }
        let doc = self.inner.borrow().doc_id;
        for (path, f) in crate::host::exposed_since(self.host_exposed) {
            if self.own_exposed.iter().any(|(own, _)| own == &path) {
                continue;
            }
            let call = crate::host::Call { doc };
            let installed = s.expose(&path, Box::new(move |args| f(&call, args)));
            if let Err(e) = installed {
                self.diagnostics.emit(Diagnostic::new(
                    DiagnosticLevel::Error,
                    "engine.script",
                    format!("exposing {path}: {e}"),
                ));
            }
        }
        self.host_exposed = count;
    }

    /// Make the Rust function `f` callable from this document's script as
    /// `path` (ADR-0167): `doc.expose("app.save", |call, args| ...)` ->
    /// `app.save(...)` in JS. Arguments and the result are
    /// [`rwg_value::Value`]s (plain data: numbers, strings, arrays, maps);
    /// `Err(msg)` throws an `Error` in script. Registration does not eagerly
    /// start a runtime and outlives [`Self::load_html`]. It is local to this
    /// document and overrides the engine's function at the same path.
    /// `f` runs inside the script call: to change the document, capture a
    /// [`DocumentRemote`] and post.
    #[cfg(feature = "script")]
    pub fn expose(
        &mut self,
        path: &str,
        f: impl Fn(&crate::host::Call, &[rwg_value::Value]) -> Result<rwg_value::Value, String>
        + 'static,
    ) -> ScriptResult<()> {
        if !rwg_script::is_dotted_path(path) {
            return Err(rwg_script::ScriptError::Native(format!(
                "'{path}' is not a dotted path of identifiers"
            )));
        }
        let f: crate::host::ExposedFn = Rc::new(f);
        if let Some((_, previous)) = self.own_exposed.iter_mut().find(|(own, _)| own == path) {
            *previous = f.clone();
        } else {
            self.own_exposed.push((path.to_owned(), f.clone()));
        }
        self.install_local_exposed(path, f)
    }

    fn install_local_exposed(&self, path: &str, f: crate::host::ExposedFn) -> ScriptResult<()> {
        let Some(script) = &self.script else {
            return Ok(());
        };
        let call = crate::host::Call {
            doc: self.inner.borrow().doc_id,
        };
        script.expose(path, Box::new(move |args| f(&call, args)))
    }

    /// Call the script function at `path` (`"render"`, `"app.ui.refresh"`)
    /// with `args`, getting its result as a [`rwg_value::Value`]
    /// (ADR-0168) - without building source text for
    /// [`Self::eval_script`]. Starts the runtime on first use.
    #[cfg(feature = "script")]
    pub fn call(
        &mut self,
        path: &str,
        args: &[rwg_value::Value],
    ) -> ScriptResult<rwg_value::Value> {
        if self.script.is_none() {
            self.enable_script()?;
        }
        self.install_host_exposed();
        let out = self.script.as_ref().unwrap().call(path, args);
        // what the function removed: settled now, as after `eval_script`
        self.reap_script_side();
        out
    }

    /// Evaluate a script in global scope. Starts the runtime on first use.
    #[cfg(feature = "script")]
    pub fn eval_script(&mut self, src: &str) -> ScriptResult<String> {
        if self.script.is_none() {
            self.enable_script()?;
        }
        self.install_host_exposed();
        let out = self.script.as_ref().unwrap().eval(src);
        // a script that removed nodes: settle the JS-listener cleanup now, not
        // on the next pump (review2 P0).
        self.reap_script_side();
        out
    }

    /// Number of live QuickJS event listeners (tests / diagnostics). `0` if the
    /// script runtime has not started.
    #[cfg(feature = "script")]
    pub fn script_listener_count(&self) -> usize {
        self.script.as_ref().map_or(0, |s| s.listener_count())
    }

    /// Live QuickJS-managed bytes; zero when no page runtime exists.
    /// This excludes the DOM, compiled Rust state and host resource cache.
    #[cfg(feature = "script")]
    pub fn script_heap_bytes(&self) -> usize {
        self.script.as_ref().map_or(0, |s| s.heap_bytes())
    }
}
