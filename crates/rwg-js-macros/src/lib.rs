//! Host-side expansion for rwg::include_js!; compilation uses rwg-js-compiler.
use proc_macro::TokenStream;
use quote::quote;
use rwg_js_compiler::DebugInfo;
use syn::{
    Ident, LitStr, Token,
    parse::{Parse, ParseStream},
    parse_macro_input,
};

struct Input {
    path: LitStr,
    mode: Ident,
    debug_info: DebugInfo,
}
impl Parse for Input {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let path = input.parse()?;
        input.parse::<Token![,]>()?;
        let mode = input.parse()?;
        let debug_info = if input.is_empty() {
            DebugInfo::default()
        } else {
            input.parse::<Token![,]>()?;
            let info: Ident = input.parse()?;
            match info.to_string().as_str() {
                "none" => DebugInfo::None,
                "lines" => DebugInfo::Lines,
                "full" => DebugInfo::Full,
                _ => return Err(syn::Error::new(info.span(), "expected none, lines or full")),
            }
        };
        Ok(Self {
            path,
            mode,
            debug_info,
        })
    }
}

/// Include versioned bytecode directly, without an engine/resource dependency.
#[proc_macro]
pub fn include_js_bytecode(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as Input);
    expand(input, true)
        .unwrap_or_else(|e| e.into_compile_error())
        .into()
}

/// Include source without running the JavaScript compiler.
#[proc_macro]
pub fn include_js_source(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as Input);
    expand(input, false)
        .unwrap_or_else(|e| e.into_compile_error())
        .into()
}

fn expand(input: Input, bytecode: bool) -> syn::Result<proc_macro2::TokenStream> {
    let mode = match input.mode.to_string().as_str() {
        "script" => rwg_js_compiler::Mode::Script,
        "module" => rwg_js_compiler::Mode::Module,
        _ => {
            return Err(syn::Error::new(
                input.mode.span(),
                "expected script or module",
            ));
        }
    };
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .ok_or_else(|| syn::Error::new(input.path.span(), "missing CARGO_MANIFEST_DIR"))?;
    let path = std::path::Path::new(&manifest).join(input.path.value());
    let path_literal = LitStr::new(&path.to_string_lossy(), input.path.span());
    if !bytecode {
        return Ok(quote!(include_str!(#path_literal)));
    }
    let source = std::fs::read_to_string(&path)
        .map_err(|e| syn::Error::new(input.path.span(), format!("{}: {e}", path.display())))?;
    let compiler =
        rwg_js_compiler::Compiler::new().map_err(|e| syn::Error::new(input.path.span(), e))?;
    let bytes = compiler
        .debug_info(input.debug_info)
        .compile(&input.path.value(), &source, mode)
        .map_err(|e| syn::Error::new(input.path.span(), e))?;
    let bytes = proc_macro2::Literal::byte_string(&bytes);
    Ok(quote!({
        const _: &[u8] = include_bytes!(#path_literal);
        #bytes
    }))
}
