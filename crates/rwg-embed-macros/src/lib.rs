//! Prepared-resource derive using rust-embed, independent of the JS compiler.
use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use quote::{format_ident, quote};
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use syn::{Data, DeriveInput, Fields, LitStr, parse_macro_input};

const METADATA: &str = ".rwg-assets.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    version: u32,
    source: PathBuf,
    modules: Vec<String>,
    scripts: Vec<String>,
    includes: Vec<String>,
    excludes: Vec<String>,
    bytecode: bool,
    artifacts: Vec<(String, String)>,
}

/// Implement AppAssets over original resources and prepared JS artifacts.
#[proc_macro_derive(Embed, attributes(folder))]
pub fn embed(input: TokenStream) -> TokenStream {
    expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(|e| e.into_compile_error())
        .into()
}

fn expand(input: DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    if !matches!(&input.data, Data::Struct(data) if matches!(data.fields, Fields::Unit))
        || !input.generics.params.is_empty()
    {
        return Err(syn::Error::new_spanned(
            &input,
            "rwg::Embed requires a unit struct without generics",
        ));
    }
    let mut folders = input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("folder"));
    let folder = folders.next().ok_or_else(|| {
        syn::Error::new_spanned(&input, "expected #[folder = \"$MY_APP_ASSETS\"]")
    })?;
    let folder: LitStr = match &folder.meta {
        syn::Meta::NameValue(meta) => {
            let value = &meta.value;
            syn::parse2(quote!(#value))?
        }
        _ => return Err(syn::Error::new_spanned(folder, "expected a folder string")),
    };
    if folders.next().is_some() {
        return Err(syn::Error::new_spanned(
            &input,
            "expected exactly one folder attribute",
        ));
    }
    let error = |message: String| syn::Error::new(folder.span(), message);
    let prepared = resolve_folder(&folder.value()).map_err(&error)?;
    let metadata_path = prepared.join(METADATA);
    let bytes = std::fs::read(&metadata_path).map_err(|e| {
        error(format!(
            "{}: {e}; prepare this directory with rwg_js_compiler::Assets in build.rs",
            metadata_path.display()
        ))
    })?;
    let metadata = parse_metadata(&bytes).map_err(&error)?;
    let literal = |path: &Path| -> syn::Result<LitStr> {
        path.to_str()
            .map(|s| LitStr::new(s, folder.span()))
            .ok_or_else(|| error("asset path is not UTF-8".into()))
    };
    let dependency = literal(&metadata_path)?;
    let original = literal(&metadata.source)?;
    let executable = literal(if metadata.bytecode {
        &prepared
    } else {
        &metadata.source
    })?;
    let selected: Vec<_> = metadata.modules.iter().chain(&metadata.scripts).collect();
    // Generated directories contain only selected JS plus private metadata.
    // Use the same selection globs, including for filenames with glob syntax.
    let executable_includes = &selected;
    let empty = executable_includes
        .is_empty()
        .then(|| quote!(#[exclude = "**"]));
    let includes = &metadata.includes;
    let excludes = &metadata.excludes;
    let paths = metadata.artifacts.iter().map(|(path, _)| path);
    let mimes = metadata.artifacts.iter().map(|(_, mime)| mime);
    let facade = match crate_name("rwg").map_err(|e| error(e.to_string()))? {
        FoundCrate::Itself => quote!(::rwg),
        FoundCrate::Name(name) => {
            let name = syn::Ident::new(&name, folder.span());
            quote!(::#name)
        }
    };
    let embed_path = quote!(#facade::__embed::rust_embed);
    let crate_path = LitStr::new(&embed_path.to_string(), folder.span());
    let name = &input.ident;
    let ordinary = format_ident!("__RwgEmbedOrdinaryFor{}", name);
    let executable_type = format_ident!("__RwgEmbedExecutableFor{}", name);
    Ok(quote! {
        const _: () = {
            // Tell rustc about metadata read by this procedural macro.
            const _: &str = include_str!(#dependency);

            #[derive(#embed_path::Embed)]
            #[crate_path = #crate_path]
            #[folder = #original]
            #(#[include = #includes])*
            #(#[exclude = #excludes])*
            #(#[exclude = #selected])*
            #[exclude = ".rwg-assets.json"]
            struct #ordinary;

            #[derive(#embed_path::Embed)]
            #[crate_path = #crate_path]
            #[folder = #executable]
            #(#[include = #executable_includes])*
            #empty
            #[exclude = ".rwg-assets.json"]
            struct #executable_type;

            impl #name {
                /// Read a packaged resource with its content type.
                pub fn get(path: &str) -> ::std::option::Option<#facade::resources::Response> {
                    use #facade::resources::AppAssets as _;
                    #facade::resources::RustEmbedAssets::<#executable_type>::with_types(
                        &[#((#paths, #mimes)),*]
                    ).get(path).or_else(|| {
                        #facade::resources::RustEmbedAssets::<#ordinary>::new().get(path)
                    })
                }

                /// Enumerate public resource paths, without metadata or duplicates.
                pub fn iter() -> impl ::std::iter::Iterator<Item = ::std::borrow::Cow<'static, str>> + 'static {
                    #executable_type::iter().chain(#ordinary::iter())
                }
            }

            impl #facade::resources::AppAssets for #name {
                fn get(&self, path: &str) -> ::std::option::Option<#facade::resources::Response> {
                    Self::get(path)
                }
            }
        };
    })
}

fn resolve_folder(folder: &str) -> Result<PathBuf, String> {
    let path = if let Some(variable) = folder.strip_prefix('$') {
        let variable = variable
            .strip_prefix('{')
            .and_then(|v| v.strip_suffix('}'))
            .unwrap_or(variable);
        PathBuf::from(
            std::env::var_os(variable)
                .ok_or_else(|| format!("missing asset environment variable {variable}"))?,
        )
    } else {
        PathBuf::from(folder)
    };
    if path.is_absolute() {
        Ok(path)
    } else {
        Ok(PathBuf::from(
            std::env::var_os("CARGO_MANIFEST_DIR").ok_or("missing CARGO_MANIFEST_DIR")?,
        )
        .join(path))
    }
}

fn parse_metadata(bytes: &[u8]) -> Result<Metadata, String> {
    let metadata: Metadata =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid {METADATA}: {e}"))?;
    if metadata.version != 1 {
        return Err(format!(
            "unsupported {METADATA} version {}; expected 1",
            metadata.version
        ));
    }
    if !metadata.source.is_absolute() {
        return Err("asset source directory must be absolute".into());
    }
    let mut previous: Option<&str> = None;
    for (path, mime) in &metadata.artifacts {
        if !metadata.bytecode
            || path.is_empty()
            || path.contains('\\')
            || Path::new(path)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
            || path == METADATA
            || previous.is_some_and(|p| p >= path.as_str())
            || !matches!(
                mime.as_str(),
                "application/x-rwg-quickjs-module" | "application/x-rwg-quickjs-script"
            )
        {
            return Err(format!("invalid prepared artifact: {path}"));
        }
        previous = Some(path);
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> serde_json::Value {
        serde_json::json!({
            "version": 1,
            "source": std::env::current_dir().unwrap(),
            "modules": ["modules/**/*.js"], "scripts": [],
            "includes": [], "excludes": [], "bytecode": true,
            "artifacts": [["modules/a.js", "application/x-rwg-quickjs-module"]],
        })
    }

    #[test]
    fn metadata_errors_are_reported_before_expansion() {
        let valid = metadata();
        assert!(parse_metadata(&serde_json::to_vec(&valid).unwrap()).is_ok());
        for (key, value) in [
            ("version", serde_json::json!(2)),
            ("source", serde_json::json!("relative/assets")),
            ("bytecode", serde_json::json!(false)),
            (
                "artifacts",
                serde_json::json!([["../escape.js", "application/x-rwg-quickjs-module"]]),
            ),
            (
                "artifacts",
                serde_json::json!([["modules/a.js", "text/javascript"]]),
            ),
            (
                "artifacts",
                serde_json::json!([
                    ["modules/a.js", "application/x-rwg-quickjs-module"],
                    ["modules/a.js", "application/x-rwg-quickjs-module"]
                ]),
            ),
        ] {
            let mut invalid = metadata();
            invalid[key] = value;
            assert!(
                parse_metadata(&serde_json::to_vec(&invalid).unwrap()).is_err(),
                "{invalid}"
            );
        }
        assert!(parse_metadata(b"not json").is_err());
    }

    #[test]
    fn derive_rejects_unsupported_structs_and_attributes() {
        for input in [
            "struct Assets { field: u8 }",
            "enum Assets { A }",
            "struct Assets<T>;",
            "struct Assets;",
            "#[folder(assets)] struct Assets;",
            "#[folder=1] struct Assets;",
            "#[folder=\"one\"] #[folder=\"two\"] struct Assets;",
        ] {
            assert!(expand(syn::parse_str(input).unwrap()).is_err(), "{input}");
        }
    }
}
