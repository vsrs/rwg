//! The script's globals: the `__rwg_*` bindings over a [`BindingHost`],
//! and how values cross between Rust and JS.

use super::*;
use rwg_value::names::ident;

mod dataset;
mod style;

/// `event.clipboardData` for a clipboard event (ADR-0091): plain text only -
/// `getData` / `setData` / `clearData` for `"text/plain"` (or `"text"`),
/// `types`. Other formats read empty and are ignored when set.
pub(crate) fn clipboard_data<'js>(ctx: &Ctx<'js>, clip: &ClipboardCell) -> Object<'js> {
    let is_text = |fmt: &str| {
        let f = fmt.trim().to_ascii_lowercase();
        f == "text/plain" || f == ident::TEXT
    };
    let o = Object::new(ctx.clone()).unwrap();
    let c = clip.clone();
    let _ = o.set(
        ident::GET_DATA,
        Function::new(ctx.clone(), move |fmt: String| -> String {
            match &c.borrow().0 {
                Some(t) if is_text(&fmt) => t.clone(),
                _ => String::new(),
            }
        })
        .unwrap(),
    );
    let c = clip.clone();
    let _ = o.set(
        ident::SET_DATA,
        Function::new(ctx.clone(), move |fmt: String, value: String| {
            if is_text(&fmt) {
                *c.borrow_mut() = (Some(value), true);
            }
        })
        .unwrap(),
    );
    let c = clip.clone();
    let _ = o.set(
        ident::CLEAR_DATA,
        Function::new(ctx.clone(), move || {
            *c.borrow_mut() = (None, true);
        })
        .unwrap(),
    );
    let types: Vec<&str> = if clip.borrow().0.is_some() {
        vec!["text/plain"]
    } else {
        vec![]
    };
    let _ = o.set(ident::TYPES, types);
    o
}

pub(crate) fn make_element<'js>(ctx: &Ctx<'js>, id: u64) -> JsValue<'js> {
    if id == 0 {
        return JsValue::new_null(ctx.clone());
    }
    // call the JS `__rwg_makeElement(id)` factory installed by the prelude
    let globals = ctx.globals();
    if let Ok(f) = globals.get::<_, Function>("__rwg_makeElement")
        && let Ok(v) = f.call::<_, JsValue>((id as f64,))
    {
        return v;
    }
    JsValue::new_null(ctx.clone())
}

pub(crate) fn install_globals<'js, H: BindingHost + 'static>(
    ctx: &Ctx<'js>,
    host: &Rc<RefCell<H>>,
    listeners: &Rc<RefCell<Listeners>>,
    next_id: &Rc<Cell<u64>>,
    diagnostics: &Diagnostics,
) -> ScriptResult<()> {
    let g = ctx.globals();

    #[cfg(feature = "table")]
    crate::table::install(ctx, host, diagnostics)?;
    #[cfg(feature = "vtree")]
    crate::vtree::install(ctx, host, diagnostics)?;

    #[cfg(all(
        any(windows, target_os = "macos", target_os = "linux"),
        feature = "system-drag-drop"
    ))]
    {
        let host = host.clone();
        let native = Function::new(ctx.clone(), move |options: JsValue, token: f64| {
            let options = crate::drag_value::source_value(options, 0)?;
            Ok::<_, rwg_rquickjs::Error>(
                host.borrow_mut().perform_drag(options, token as u64).err(),
            )
        })
        .map_err(qerr)?;
        g.set("__rwg_performDrag", native).map_err(qerr)?;
    }

    #[cfg(feature = "system-dialogs")]
    {
        let host = host.clone();
        let native = Function::new(
            ctx.clone(),
            move |save: bool, options: JsValue, token: f64| -> String {
                let options = js_to_value(&options);
                let token = (token > 0.0 && token.is_finite()).then_some(token as u64);
                match host.borrow_mut().file_dialog(save, &options, token) {
                    Ok(value) => format!("={}", value.to_json()),
                    Err(error) => format!("!{error}"),
                }
            },
        )
        .map_err(qerr)?;
        g.set("__rwg_fileDialog", native).map_err(qerr)?;
    }
    #[cfg(feature = "system-dialogs")]
    {
        let host = host.clone();
        let native = Function::new(ctx.clone(), move |options: JsValue, token: f64| -> String {
            let options = js_to_value(&options);
            let token = (token > 0.0 && token.is_finite()).then_some(token as u64);
            match host.borrow_mut().folder_dialog(&options, token) {
                Ok(value) => format!("={}", value.to_json()),
                Err(error) => format!("!{error}"),
            }
        })
        .map_err(qerr)?;
        g.set("__rwg_folderDialog", native).map_err(qerr)?;
    }

    macro_rules! h {
        ($name:literal, $closure:expr) => {
            g.set($name, Function::new(ctx.clone(), $closure).map_err(qerr)?)
                .map_err(qerr)?;
        };
    }

    // --- console -----------------------------------------------------
    let console = Object::new(ctx.clone()).map_err(qerr)?;
    let mk_log = |level: DiagnosticLevel| {
        let diagnostics = diagnostics.clone();
        move |args: rwg_rquickjs::function::Rest<JsValue>| {
            let parts: Vec<String> = args.0.iter().map(stringify).collect();
            diagnostics.emit(Diagnostic::new(level, "script.console", parts.join(" ")));
        }
    };
    console
        .set(
            ident::LOG,
            Function::new(ctx.clone(), mk_log(DiagnosticLevel::Info)).map_err(qerr)?,
        )
        .map_err(qerr)?;
    console
        .set(
            ident::WARN,
            Function::new(ctx.clone(), mk_log(DiagnosticLevel::Warn)).map_err(qerr)?,
        )
        .map_err(qerr)?;
    console
        .set(
            ident::ERROR,
            Function::new(ctx.clone(), mk_log(DiagnosticLevel::Error)).map_err(qerr)?,
        )
        .map_err(qerr)?;
    console
        .set(
            ident::INFO,
            Function::new(ctx.clone(), mk_log(DiagnosticLevel::Info)).map_err(qerr)?,
        )
        .map_err(qerr)?;
    g.set(ident::CONSOLE, console).map_err(qerr)?;

    // window is the outermost event target (ADR-0034); the prelude registers its
    // listeners against this reserved node key.
    g.set("__RWG_WINDOW_KEY", WINDOW_KEY as f64).map_err(qerr)?;

    // Pure string parsing, no `host` needed -- shared with `rwg-dom`'s HTML
    // tokenizer via `rwg_value::shorthand` so the two don't drift (they used
    // to: this crate had a hand-rolled JS regex covering only `.`/`#`/`|`,
    // rwg-dom's own copy separately grew `(name)`/`^key`). The prelude's own
    // `__rwg_splitTag` calls this instead of parsing the tag string itself.
    // JS can't receive a `(String, Vec<(String,String)>)` tuple directly, so
    // the base tag rides as a length-1 first row, `["baseTag"]`, ahead of the
    // `[key, value]` attribute rows -- same convention `__rwg_attrs` below
    // uses for its own `Vec<(String,String)>`.
    h!(
        "__rwg_splitTagShorthand",
        move |tag: String| -> Vec<Vec<String>> {
            let (base, attrs) = rwg_value::shorthand::split_tag(&tag);
            let mut rows = vec![vec![base]];
            rows.extend(attrs.into_iter().map(|(k, v)| vec![k, v]));
            rows
        }
    );

    let hc = host.clone();
    h!("__rwg_documentReady", move || -> String {
        hc.borrow_mut().document_ready_state().to_string()
    });
    let hc = host.clone();
    h!("__rwg_eventName", move |name: String| -> String {
        hc.borrow_mut().event_name(&name)
    });

    // --- DOM reads -------------------------------------------------
    style::install(ctx, host)?;
    dataset::install(ctx, host)?;
    h!(
        "__rwg_cssName",
        |name: rwg_rquickjs::String<'_>| -> rwg_rquickjs::Result<String> {
            let name = name.to_cstring()?;
            Ok(rwg_value::names::css_property_name(name.as_ref()).into_owned())
        }
    );
    h!("__rwg_dataName", |name: rwg_rquickjs::String<'_>,
                          attribute: bool|
     -> rwg_rquickjs::Result<String> {
        let name = name.to_cstring()?;
        Ok(if attribute {
            rwg_value::names::data_attribute_name(name.as_ref())
        } else {
            rwg_value::names::data_property_name(name.as_ref())
        })
    });
    let hc = host.clone();
    h!("__rwg_createJsxHost", move |name: rwg_rquickjs::String<
        '_,
    >|
          -> rwg_rquickjs::Result<
        f64,
    > {
        let name = name.to_cstring()?;
        let tag = rwg_value::names::component_tag(name.as_ref());
        Ok(hc.borrow_mut().create_element(&tag) as f64)
    });
    let hc = host.clone();
    h!("__rwg_firstElementChild", move |node: f64| -> f64 {
        hc.borrow_mut().first_element_child(node as u64) as f64
    });
    let hc = host.clone();
    h!(
        "__rwg_reorderChildren",
        move |parent: f64, desired: Vec<f64>| {
            let desired: Vec<u64> = desired.into_iter().map(|id| id as u64).collect();
            hc.borrow_mut().reorder_children(parent as u64, &desired);
        }
    );
    let hc = host.clone();
    h!(
        "__rwg_selectorError",
        move |sel: String| -> Option<String> { hc.borrow_mut().selector_error(&sel) }
    );
    let hc = host.clone();
    h!("__rwg_query", move |scope: f64, sel: String| -> f64 {
        hc.borrow_mut().query_selector(scope as u64, &sel) as f64
    });
    let hc = host.clone();
    h!("__rwg_queryAll", move |scope: f64,
                               sel: String|
          -> Vec<f64> {
        hc.borrow_mut()
            .query_selector_all(scope as u64, &sel)
            .into_iter()
            .map(|x| x as f64)
            .collect()
    });
    let hc = host.clone();
    h!("__rwg_closest", move |node: f64, sel: String| -> f64 {
        hc.borrow_mut().closest(node as u64, &sel) as f64
    });
    let hc = host.clone();
    h!("__rwg_matches", move |node: f64, sel: String| -> bool {
        hc.borrow_mut().matches(node as u64, &sel)
    });
    let hc = host.clone();
    h!("__rwg_closePopup", move |node: f64| -> bool {
        hc.borrow_mut().close_popup(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_tag", move |node: f64| -> Option<String> {
        hc.borrow_mut().tag_name(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_nodeAlive", move |node: f64| -> bool {
        hc.borrow_mut().node_alive(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_getAttr", move |node: f64,
                              name: String|
          -> Option<String> {
        hc.borrow_mut().get_attr(node as u64, &name)
    });
    let hc = host.clone();
    h!("__rwg_classList", move |node: f64| -> Vec<String> {
        hc.borrow_mut().class_list(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_text", move |node: f64| -> String {
        hc.borrow_mut().text_content(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_innerHTML", move |node: f64| -> String {
        hc.borrow_mut().get_inner_html(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_outerHTML", move |node: f64| -> String {
        hc.borrow_mut().get_outer_html(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_parent", move |node: f64| -> f64 {
        hc.borrow_mut().parent(node as u64) as f64
    });
    let hc = host.clone();
    h!("__rwg_children", move |node: f64| -> Vec<f64> {
        hc.borrow_mut()
            .children(node as u64)
            .into_iter()
            .map(|x| x as f64)
            .collect()
    });
    let hc = host.clone();
    h!("__rwg_childNodes", move |node: f64| -> Vec<f64> {
        hc.borrow_mut()
            .child_nodes(node as u64)
            .into_iter()
            .map(|x| x as f64)
            .collect()
    });
    // Alternate ids and keys in one flat snapshot. Keep unkeyed nodes
    // (including text) so the reconciler can reap them after a match.
    let hc = host.clone();
    h!("__rwg_keyedChildren", move |ctx: Ctx<'js>, node: f64| {
        let out = rwg_rquickjs::Array::new(ctx)?;
        let ids = hc.borrow_mut().child_nodes(node as u64);
        for (i, id) in ids.into_iter().enumerate() {
            let key = hc.borrow_mut().get_attr(id, "key");
            out.set(i * 2, id as f64)?;
            out.set(i * 2 + 1, key)?;
        }
        Ok::<_, rwg_rquickjs::Error>(out)
    });
    let hc = host.clone();
    h!("__rwg_hasState", move |node: f64, name: String| -> bool {
        hc.borrow_mut().has_state(node as u64, &name)
    });
    let hc = host.clone();
    h!("__rwg_documentElement", move || -> f64 {
        hc.borrow_mut().document_element() as f64
    });
    let hc = host.clone();
    h!("__rwg_documentTitle", move || -> String {
        hc.borrow_mut().document_title()
    });
    let hc = host.clone();
    h!("__rwg_setDocumentTitle", move |title: String| {
        hc.borrow_mut().set_document_title(&title)
    });
    let hc = host.clone();
    h!("__rwg_documentNode", move || -> f64 {
        hc.borrow_mut().document_node() as f64
    });
    let hc = host.clone();
    h!("__rwg_body", move || -> f64 {
        hc.borrow_mut().body_element() as f64
    });
    let hc = host.clone();
    h!("__rwg_getElementById", move |id: String| -> f64 {
        hc.borrow_mut().element_by_id(&id) as f64
    });

    // --- DOM writes ---------------------------------------------
    let hc = host.clone();
    h!("__rwg_setAttr", move |node: f64,
                              name: String,
                              val: String| {
        let mut b = hc.borrow_mut();
        b.set_attr(node as u64, &name, &val);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_removeAttr", move |node: f64, name: String| {
        let mut b = hc.borrow_mut();
        b.remove_attr(node as u64, &name);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_setClass", move |node: f64,
                               class: String,
                               on: bool| {
        let mut b = hc.borrow_mut();
        b.set_class(node as u64, &class, on);
        b.request_update();
    });
    // --- composite controls (ADR-0134) ----------------------------
    // --- focus (ADR-0181) ------------------------------------------
    let hc = host.clone();
    h!("__rwg_activeElement", move || -> f64 {
        hc.borrow_mut().active_element() as f64
    });
    let hc = host.clone();
    h!("__rwg_focus", move |node: f64, on: bool| {
        let mut b = hc.borrow_mut();
        b.focus(node as u64, on);
        b.request_update();
    });
    // --- dialogs from content (ADR-0189) ----------------------------
    let hc = host.clone();
    h!("__rwg_requestModal", move |node: f64, options: JsValue| {
        let mut b = hc.borrow_mut();
        b.request_modal(node as u64, &js_to_value(&options));
        b.request_update();
    });
    // --- observers (ADR-0179) -------------------------------------
    let hc = host.clone();
    h!("__rwg_watchMutations", move |flat: Vec<f64>| {
        let watch = flat
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[n, subtree]| (n as u64, subtree != 0.0))
            .collect();
        hc.borrow_mut().watch_mutations(watch);
    });
    let hc = host.clone();
    h!("__rwg_takeMutations", move || -> String {
        value_to_json(&hc.borrow_mut().take_mutations())
    });
    let hc = host.clone();
    h!("__rwg_watchResize", move |nodes: Vec<f64>, fresh: f64| {
        let mut b = hc.borrow_mut();
        b.watch_resize(nodes.into_iter().map(|n| n as u64).collect(), fresh as u64);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_setDisabledScope", move |node: f64, on: bool| {
        let mut b = hc.borrow_mut();
        b.set_disabled_scope(node as u64, on);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_disabledScope", move |node: f64| -> bool {
        hc.borrow_mut().disabled_scope(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_setControlTarget", move |h: f64,
                                       target: f64|
          -> bool {
        hc.borrow_mut().set_control_target(h as u64, target as u64)
    });
    let hc = host.clone();
    h!("__rwg_controlTarget", move |h: f64| -> f64 {
        hc.borrow_mut().control_target(h as u64) as f64
    });

    let hc = host.clone();
    h!("__rwg_setState", move |node: f64,
                               name: String,
                               on: bool| {
        let mut b = hc.borrow_mut();
        b.set_state(node as u64, &name, on);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_setText", move |node: f64, text: String| {
        let mut b = hc.borrow_mut();
        b.set_text_content(node as u64, &text);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_setHTML", move |node: f64, html: String| {
        let mut b = hc.borrow_mut();
        b.set_inner_html(node as u64, &html);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_append", move |parent: f64, child: f64| {
        let mut b = hc.borrow_mut();
        b.append_child(parent as u64, child as u64);
        b.request_update();
    });
    let hc = host.clone();
    h!(
        "__rwg_insertBefore",
        move |parent: f64, child: f64, reference: f64| {
            let mut b = hc.borrow_mut();
            b.insert_before(parent as u64, child as u64, reference as u64);
            b.request_update();
        }
    );
    let hc = host.clone();
    h!("__rwg_attrNames", move |node: f64| -> Vec<String> {
        hc.borrow_mut().attr_names(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_attrs", move |node: f64| -> Vec<Vec<String>> {
        hc.borrow_mut()
            .attrs(node as u64)
            .into_iter()
            .map(|(k, v)| vec![k, v])
            .collect()
    });
    let hc = host.clone();
    let lc = listeners.clone();
    h!("__rwg_remove", move |node: f64| {
        lc.borrow_mut().drop_node(node as u64);
        let mut b = hc.borrow_mut();
        b.remove_node(node as u64);
        b.request_update();
    });
    let hc = host.clone();
    h!("__rwg_create", move |tag: String| -> f64 {
        hc.borrow_mut().create_element(&tag) as f64
    });
    let hc = host.clone();
    h!("__rwg_bindJsxComponent", move |node: f64| {
        hc.borrow_mut().bind_jsx_component(node as u64);
    });
    let hc = host.clone();
    h!("__rwg_createText", move |text: String| -> f64 {
        hc.borrow_mut().create_text(&text) as f64
    });
    let hc = host.clone();
    h!("__rwg_patchLeaf", move |parent: f64,
                                text: Option<String>|
          -> bool {
        hc.borrow_mut().patch_leaf(parent as u64, text)
    });
    let hc = host.clone();
    h!("__rwg_setNodeText", move |node: f64, text: String| {
        let mut b = hc.borrow_mut();
        b.set_node_text(node as u64, &text);
        b.request_update();
    });

    // --- events -------------------------------------------------
    let lc = listeners.clone();
    let nc = next_id.clone();
    h!("__rwg_on", move |node: f64,
                         event: String,
                         cb: Function<'_>,
                         once: bool,
                         capture: bool|
          -> f64 {
        let id = nc.get();
        nc.set(id + 1);
        let persistent = Persistent::save(&cb.ctx().clone(), cb);
        lc.borrow_mut().insert(
            id,
            Listener {
                node: node as u64,
                event,
                func: persistent,
                once,
                capture,
            },
        );
        id as f64
    });
    let lc = listeners.clone();
    h!("__rwg_off", move |lid: f64| {
        lc.borrow_mut().remove(lid as u64);
    });

    // --- timers (ADR-0099) ----------------------------------------
    let hc = host.clone();
    h!("__rwg_timerAdd", move |delay: f64, repeat: bool| -> f64 {
        hc.borrow_mut().timer_add(delay, repeat) as f64
    });
    let hc = host.clone();
    h!("__rwg_timerClear", move |id: f64| {
        hc.borrow_mut().timer_clear(id as u64)
    });
    let hc = host.clone();
    h!("__rwg_requestFrame", move || hc
        .borrow_mut()
        .request_frame());

    // --- el.animate (ADR-0102) -------------------------------------
    let hc = host.clone();
    h!("__rwg_animate", move |node: f64,
                              offsets: Vec<f64>,
                              easings: Vec<String>,
                              decls: Vec<String>,
                              timing: Vec<f64>,
                              words: Vec<String>|
          -> f64 {
        let word = |i: usize| words.get(i).cloned().unwrap_or_default();
        let anim = ScriptAnimation {
            offsets,
            easings,
            decls,
            duration: timing.first().copied().unwrap_or(0.0),
            delay: timing.get(1).copied().unwrap_or(0.0),
            iterations: timing.get(2).copied().unwrap_or(1.0),
            easing: word(0),
            direction: word(1),
            fill: word(2),
        };
        hc.borrow_mut().animate(node as u64, &anim) as f64
    });
    let hc = host.clone();
    h!("__rwg_animCtl", move |id: f64, op: String| {
        hc.borrow_mut().animation_control(id as u64, &op)
    });

    // --- scrolling (ADR-0101) -------------------------------------
    let hc = host.clone();
    h!("__rwg_metric", move |node: f64,
                             name: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<f64> {
        Ok(hc
            .borrow_mut()
            .dom_metric(node as u64, name.to_cstring()?.as_ref()))
    });
    let hc = host.clone();
    h!("__rwg_related", move |node: f64,
                              name: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<f64> {
        Ok(hc
            .borrow_mut()
            .related_element(node as u64, name.to_cstring()?.as_ref()) as f64)
    });
    let hc = host.clone();
    h!("__rwg_elementFromPoint", move |x: f64, y: f64| -> f64 {
        hc.borrow_mut().element_from_point(x, y) as f64
    });
    let hc = host.clone();
    h!("__rwg_sourceURL", move |node: f64| -> String {
        hc.borrow_mut().source_url(node as u64)
    });
    let hc = host.clone();
    h!("__rwg_clientRect", move |node: f64| -> Vec<f64> {
        hc.borrow_mut()
            .client_rect(node as u64)
            .map_or_else(Vec::new, |r| r.to_vec())
    });
    let hc = host.clone();
    h!("__rwg_computedStyle", move |node: f64,
                                    name: String|
          -> String {
        hc.borrow_mut()
            .computed_style(node as u64, &name)
            .unwrap_or_default()
    });
    let hc = host.clone();
    h!("__rwg_scrollPos", move |node: f64| -> Vec<f64> {
        let (x, y) = hc.borrow_mut().scroll_pos(node as u64);
        vec![x, y]
    });
    let hc = host.clone();
    h!(
        "__rwg_scroll",
        move |node: f64, x: f64, y: f64, by: bool, behavior: String| {
            hc.borrow_mut().scroll(node as u64, x, y, by, &behavior)
        }
    );
    let hc = host.clone();
    h!(
        "__rwg_scrollIntoView",
        move |node: f64, behavior: String| {
            hc.borrow_mut().scroll_into_view(node as u64, &behavior)
        }
    );

    // --- view transitions (ADR-0098) ----------------------------
    let hc = host.clone();
    h!("__rwg_startViewTransition", move |node: f64,
                                          effect: String,
                                          duration: f64,
                                          ease: String|
          -> bool {
        hc.borrow_mut()
            .start_view_transition(node as u64, &effect, duration, &ease)
    });

    // --- invoke (ADR-0132) -------------------------------------
    // `undefined`: nobody handled it; `"=" + json` a result (`"="` alone
    // for `undefined`); `"!" + message` a native error. The prelude turns
    // these into a return or a throw.
    // behavior properties (ADR-0166): "=json" a value, "!msg" an error,
    // `undefined` when no behavior has the property
    let hc = host.clone();
    h!("__rwg_getProp", move |node: f64,
                              name: String|
          -> Option<String> {
        let v = hc.borrow_mut().get_property(node as u64, &name)?;
        Some(format!("={}", value_to_json(&v)))
    });
    let hc = host.clone();
    h!("__rwg_setProp", move |node: f64,
                              name: String,
                              value: JsValue|
          -> Option<String> {
        let r = hc
            .borrow_mut()
            .set_property(node as u64, &name, &js_to_value(&value))?;
        Some(match r {
            Ok(()) => "=".to_string(),
            Err(msg) => format!("!{msg}"),
        })
    });
    let hc = host.clone();
    h!("__rwg_invoke", move |method: String,
                             node: f64,
                             args: rwg_rquickjs::function::Rest<
        JsValue,
    >|
          -> Option<String> {
        let vargs: Vec<Value> = args.0.iter().map(js_to_value).collect();
        let r = hc.borrow_mut().invoke(node as u64, &method, &vargs)?;
        Some(match r {
            Ok(Value::Undefined) => "=".to_string(),
            Ok(v) => format!("={}", value_to_json(&v)),
            Err(msg) => format!("!{msg}"),
        })
    });

    // --- script-authored event dispatch (el/window.dispatchEvent) -----
    let hc = host.clone();
    h!(
        "__rwg_dispatch",
        move |node: f64, ty: String, bubbles: bool, cancelable: bool, detail_json: String| {
            let mut b = hc.borrow_mut();
            b.dispatch_event(node as u64, &ty, bubbles, cancelable, &detail_json);
            b.request_update();
        }
    );

    Ok(())
}

// --- Value <-> JS -----------------------------------------------------

pub(crate) fn js_to_value(v: &JsValue) -> Value {
    if v.is_undefined() {
        Value::Undefined
    } else if v.is_null() {
        Value::Null
    } else if let Some(b) = v.as_bool() {
        Value::Bool(b)
    } else if let Some(i) = v.as_int() {
        Value::Int(i)
    } else if let Some(f) = v.as_float() {
        Value::Float(f)
    } else if let Some(s) = v.as_string() {
        // QuickJS's own UTF-8 straight into the value's Arc, without a Rust
        // String in between (ADR-0126). Checked: a lone surrogate isn't UTF-8
        // (`CString::as_str` would assume it is); it gives "" as before.
        let text = s.clone().to_cstring().ok();
        Value::string(
            text.as_ref()
                .and_then(|c| std::str::from_utf8(c.as_ref()).ok())
                .unwrap_or_default(),
        )
    } else if let Some(arr) = v.as_array() {
        let mut out = Vec::new();
        for i in 0..arr.len() {
            if let Ok(item) = arr.get::<JsValue>(i) {
                out.push(js_to_value(&item));
            }
        }
        Value::Array(out)
    } else if let Some(obj) = v.as_object().filter(|_| !v.is_function()) {
        // a plain object: its own enumerable properties, in order (a
        // textarea's marks, ADR-0141 section 7)
        let mut out = Vec::new();
        for (k, item) in obj.props::<String, JsValue>().flatten() {
            out.push((Value::string(k), js_to_value(&item)));
        }
        Value::Map(out)
    } else {
        Value::Undefined
    }
}

/// `a`, `a.b.c`: identifiers joined by dots (ADR-0167, ADR-0168).
/// Whether `path` is a dotted path of identifiers (`app.files.save`) - what
/// [`crate::ScriptEngine::expose`] and `call` accept.
pub fn is_dotted_path(path: &str) -> bool {
    path.split('.').all(|seg| {
        let mut c = seg.chars();
        c.next()
            .is_some_and(|h| h.is_alphabetic() || h == '_' || h == '$')
            && c.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
    })
}

pub(crate) fn value_to_json(v: &Value) -> String {
    v.to_json()
}
