//! Optional native virtual-tree source boundary.

use super::*;
use rwg_value::names::ident;

pub(super) fn install<H: BindingHost + 'static>(
    ctx: &Ctx<'_>,
    host: &Rc<RefCell<H>>,
    diagnostics: &Diagnostics,
) -> ScriptResult<()> {
    crate::source_value::install(
        ctx,
        host,
        diagnostics,
        "__rwg_vtree",
        ident::ENGINE_TREE_SOURCE,
        |host, node, token, op, data| host.tree_command(node, token, op, data),
    )
}
impl<H: BindingHost + 'static> ScriptEngine<H> {
    pub fn tree_callback(&self, token: &str, method: &str, payload: &Value) -> ScriptResult<()> {
        self.call_component_fn(
            "__rwgTreeCall",
            (token.to_owned(), method.to_owned(), payload.to_json()),
        )?;
        Ok(())
    }
}
