//! CSSOM operations borrow native attributes and cross the VM boundary once.

use super::*;
use crate::inline_style as decls;
use rwg_rquickjs::{Coerced, FromJs};
use rwg_value::names::ident;

fn read<H: BindingHost, R>(host: &Rc<RefCell<H>>, node: f64, mut f: impl FnMut(&str) -> R) -> R {
    let mut result = None;
    host.borrow_mut()
        .with_attr(node as u64, ident::STYLE, &mut |text| {
            result = Some(f(text.unwrap_or_default()));
        });
    result.expect("BindingHost::with_attr must invoke its reader")
}

fn write<H: BindingHost>(host: &Rc<RefCell<H>>, node: f64, text: &str) {
    if read(host, node, |old| old == text) {
        return;
    }
    let mut host = host.borrow_mut();
    if text.is_empty() {
        host.remove_attr(node as u64, ident::STYLE);
    } else {
        host.set_attr(node as u64, ident::STYLE, text);
    }
    host.request_update();
}

fn stringify(value: JsValue<'_>) -> rwg_rquickjs::Result<rwg_rquickjs::String<'_>> {
    if let Some(s) = value.as_string() {
        return Ok(s.clone());
    }
    // String(Symbol) is allowed; ordinary ToString(Symbol) would throw.
    let string: Function = value.ctx().globals().get(ident::STRING)?;
    string.call((value,))
}

fn important(value: JsValue<'_>) -> rwg_rquickjs::Result<bool> {
    if !Coerced::<bool>::from_js(value.ctx(), value.clone())?.0 {
        return Ok(false);
    }
    Ok(stringify(value)?
        .to_cstring()?
        .as_str()
        .eq_ignore_ascii_case("important"))
}

pub(super) fn install<H: BindingHost + 'static>(
    ctx: &Ctx<'_>,
    host: &Rc<RefCell<H>>,
) -> ScriptResult<()> {
    let g = ctx.globals();
    macro_rules! bind {
        ($name:literal, $body:expr) => {
            g.set($name, Function::new(ctx.clone(), $body).map_err(qerr)?)
                .map_err(qerr)?;
        };
    }
    let h = host.clone();
    bind!("__rwg_styleGet", move |node: f64,
                                  name: rwg_rquickjs::String<'_>,
                                  camel: bool|
          -> rwg_rquickjs::Result<String> {
        let name = name.to_cstring()?;
        let name = decls::name(name.as_ref(), camel);
        Ok(read(&h, node, |text| {
            decls::find(text, &name)
                .map(|d| d.value.to_owned())
                .unwrap_or_default()
        }))
    });
    let h = host.clone();
    bind!("__rwg_stylePriority", move |node: f64,
                                       name: rwg_rquickjs::String<
        '_,
    >|
          -> rwg_rquickjs::Result<
        bool,
    > {
        let name = name.to_cstring()?;
        let name = decls::name(name.as_ref(), false);
        Ok(read(&h, node, |text| {
            decls::find(text, &name).is_some_and(|d| d.important)
        }))
    });
    let h = host.clone();
    bind!("__rwg_styleLength", move |node: f64| -> usize {
        read(&h, node, |text| decls::declarations(text).count())
    });
    let h = host.clone();
    bind!("__rwg_styleItem", move |node: f64, index: f64| -> String {
        if !index.is_finite() || index < 0.0 || index.fract() != 0.0 {
            return String::new();
        }
        read(&h, node, |text| {
            decls::declarations(text)
                .nth(index as usize)
                .map(|d| d.name.into_owned())
                .unwrap_or_default()
        })
    });
    let h = host.clone();
    bind!("__rwg_styleText", move |node: f64| -> String {
        read(&h, node, |text| decls::serialize(text, None, 0))
    });
    let h = host.clone();
    bind!("__rwg_styleTextSet", move |node: f64,
                                      text: rwg_rquickjs::String<
        '_,
    >|
          -> rwg_rquickjs::Result<()> {
        let text = text.to_cstring()?;
        write(&h, node, &decls::serialize(text.as_ref(), None, 0));
        Ok(())
    });
    let h = host.clone();
    bind!("__rwg_styleSet", move |node: f64,
                                  name: rwg_rquickjs::String<'_>,
                                  value: rwg_rquickjs::String<'_>,
                                  priority: JsValue<'_>,
                                  camel: bool|
          -> rwg_rquickjs::Result<()> {
        let name = name.to_cstring()?;
        let name = decls::name(name.as_ref(), camel);
        let value = value.to_cstring()?;
        let value = decls::trim(value.as_ref());
        let mut text = read(&h, node, |old| {
            decls::serialize(old, Some(&name), name.len() + value.len() + 16)
        });
        // Coercion can run user code. The old declaration snapshot is prepared,
        // and no host/DOM borrow survives this call (same order as ADR-0178).
        if !value.is_empty() {
            let priority = important(priority)?;
            decls::append(&mut text, &name, value, priority);
        }
        write(&h, node, &text);
        Ok(())
    });
    let h = host.clone();
    bind!("__rwg_styleRemove", move |node: f64,
                                     original: JsValue<'_>|
          -> rwg_rquickjs::Result<
        String,
    > {
        let first = stringify(original.clone())?.to_cstring()?;
        let name = decls::name(first.as_ref(), false);
        let old = read(&h, node, |text| {
            decls::find(text, &name)
                .map(|d| d.value.to_owned())
                .unwrap_or_default()
        });
        // The original method coerces its name again for the write.
        let second = stringify(original)?.to_cstring()?;
        let name = decls::name(second.as_ref(), false);
        let text = read(&h, node, |text| decls::serialize(text, Some(&name), 0));
        write(&h, node, &text);
        Ok(old)
    });
    Ok(())
}
