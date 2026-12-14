//! Optional table provider boundary; the native host owns the protocol.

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
        "__rwg_table",
        ident::ENGINE_TABLE_SOURCE,
        |host, node, token, op, data| host.table_command(node, token, op, data),
    )
}

impl<H: BindingHost + 'static> ScriptEngine<H> {
    /// Dispatch an optional table builtin without constructing JS source.
    pub fn table_callback(&self, token: &str, method: &str, payload: &Value) -> ScriptResult<()> {
        self.call_component_fn(
            "__rwgTableCall",
            (token.to_owned(), method.to_owned(), payload.to_json()),
        )?;
        Ok(())
    }
}
