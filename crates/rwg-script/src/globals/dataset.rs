//! Fused dataset operations; attribute values are never needed for key scans.

use super::*;
use rwg_value::names::{data_attribute_name, data_property_name};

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
    bind!("__rwg_dataGet", move |node: f64,
                                 key: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<
        Option<String>,
    > {
        let key = key.to_cstring()?;
        let name = data_attribute_name(key.as_ref());
        Ok(h.borrow_mut().get_attr(node as u64, &name))
    });
    let h = host.clone();
    bind!("__rwg_dataHas", move |node: f64,
                                 key: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<bool> {
        let key = key.to_cstring()?;
        let name = data_attribute_name(key.as_ref());
        let mut present = false;
        h.borrow_mut()
            .with_attr(node as u64, &name, &mut |text| present = text.is_some());
        Ok(present)
    });
    let h = host.clone();
    bind!("__rwg_dataSet", move |node: f64,
                                 key: rwg_rquickjs::String<'_>,
                                 value: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<()> {
        let key = key.to_cstring()?;
        let name = data_attribute_name(key.as_ref());
        let value = value.to_cstring()?;
        let mut h = h.borrow_mut();
        h.set_attr(node as u64, &name, value.as_ref());
        h.request_update();
        Ok(())
    });
    let h = host.clone();
    bind!("__rwg_dataDelete", move |node: f64,
                                    key: rwg_rquickjs::String<'_>|
          -> rwg_rquickjs::Result<()> {
        let key = key.to_cstring()?;
        let name = data_attribute_name(key.as_ref());
        let mut h = h.borrow_mut();
        h.remove_attr(node as u64, &name);
        h.request_update();
        Ok(())
    });
    let h = host.clone();
    bind!("__rwg_dataKeys", move |node: f64| -> Vec<String> {
        let mut keys = Vec::new();
        h.borrow_mut().visit_attr_names(node as u64, &mut |name| {
            if name.starts_with("data-") {
                keys.push(data_property_name(name));
            }
        });
        keys
    });
    Ok(())
}
