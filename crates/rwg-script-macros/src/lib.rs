use std::collections::{HashMap, HashSet};

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Attribute, DeriveInput, FnArg, GenericParam, Ident, ImplItem, Item, ItemFn, ItemImpl, ItemMod,
    ItemStruct, LitBool, LitStr, Pat, ReturnType, Signature, Type, TypePath, Visibility,
    parse_macro_input, spanned::Spanned,
};

#[derive(Default)]
struct Options {
    name: Option<LitStr>,
    warn_skipped_generics: Option<bool>,
}

/// Export an inline Rust module as an automatically registered native ES module.
///
/// Mark a single `&rwg::Call` parameter with `#[context]` in any position
/// to receive the calling document's context. The module macro consumes
/// this marker, so it needs no import and takes no JavaScript argument.
#[proc_macro_attribute]
pub fn es_module(attr: TokenStream, input: TokenStream) -> TokenStream {
    expand(attr.into(), parse_macro_input!(input as ItemMod))
        .unwrap_or_else(|error| error.into_compile_error())
        .into()
}

/// Derive conversion from a JavaScript plain object for a Rust record.
#[proc_macro_derive(FromJs)]
pub fn derive_from_js(input: TokenStream) -> TokenStream {
    expand_from_js(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(|error| error.into_compile_error())
        .into()
}

/// Derive conversion of a Rust record to a JavaScript plain object.
#[proc_macro_derive(IntoJs)]
pub fn derive_into_js(input: TokenStream) -> TokenStream {
    expand_into_js(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(|error| error.into_compile_error())
        .into()
}

fn record_fields(input: &DeriveInput) -> syn::Result<Vec<Ident>> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &input.generics,
            "generic bridge records are not supported",
        ));
    }
    let syn::Data::Struct(strukt) = &input.data else {
        return Err(syn::Error::new_spanned(
            input,
            "bridge conversion can only be derived for structs",
        ));
    };
    match &strukt.fields {
        syn::Fields::Named(fields) => fields
            .named
            .iter()
            .map(|field| {
                field.ident.clone().ok_or_else(|| {
                    syn::Error::new_spanned(field, "bridge record field requires a name")
                })
            })
            .collect(),
        syn::Fields::Unit => Ok(Vec::new()),
        syn::Fields::Unnamed(_) => Err(syn::Error::new_spanned(
            &strukt.fields,
            "bridge conversion does not support tuple structs",
        )),
    }
}

fn expand_from_js(input: DeriveInput) -> syn::Result<TokenStream2> {
    let facade = facade_path(input.ident.span())?;
    let ident = &input.ident;
    let fields = record_fields(&input)?;
    let names = fields
        .iter()
        .map(|field| LitStr::new(&field.to_string(), field.span()));
    Ok(quote! {
        impl<'js> #facade::script::FromJs<'js> for #ident {
            fn from_js(
                ctx: &#facade::__native::Ctx<'js>,
                value: #facade::__native::JsValue<'js>,
            ) -> #facade::__native::Result<Self> {
                let object = #facade::__native::Object::from_value(value)?;
                Ok(Self {
                    #(#fields: #facade::script::FromJs::from_js(
                        ctx,
                        object.get::<_, #facade::__native::JsValue>(#names)?,
                    )?,)*
                })
            }
        }
    })
}

fn expand_into_js(input: DeriveInput) -> syn::Result<TokenStream2> {
    let facade = facade_path(input.ident.span())?;
    let ident = &input.ident;
    let fields = record_fields(&input)?;
    let names = fields
        .iter()
        .map(|field| LitStr::new(&field.to_string(), field.span()));
    Ok(quote! {
        impl<'js> #facade::script::IntoJs<'js> for #ident {
            fn into_js(
                self,
                ctx: &#facade::__native::Ctx<'js>,
            ) -> #facade::__native::Result<#facade::__native::JsValue<'js>> {
                let object = #facade::__native::Object::new(ctx.clone())?;
                #(object.set(
                    #names,
                    #facade::script::IntoJs::into_js(self.#fields, ctx)?,
                )?;)*
                Ok(object.into_value())
            }
        }
    })
}

fn expand(attr: TokenStream2, mut module: ItemMod) -> syn::Result<TokenStream2> {
    let options = parse_options(attr)?;
    let facade = facade_path(module.ident.span())?;
    let module_span = module.span();
    let content = module
        .content
        .as_mut()
        .ok_or_else(|| syn::Error::new(module_span, "rwg::es_module requires an inline module"))?;
    let module_ident = module.ident.clone();
    let module_name = options
        .name
        .as_ref()
        .map(LitStr::value)
        .unwrap_or_else(|| format!("@app/{module_ident}"));
    let module_name_lit = LitStr::new(&module_name, module_ident.span());
    let warn = options.warn_skipped_generics.unwrap_or(true);

    let generated = generate_module(&mut content.1, quote!(#module_ident), &facade, warn)?;
    content.1.extend(generated.items);

    let export_names = generated
        .exports
        .iter()
        .map(|export| export.name.clone())
        .collect::<Vec<_>>();
    let export_names_again = export_names.clone();
    let export_values = generated
        .exports
        .iter()
        .map(|export| export.value.clone())
        .collect::<Vec<_>>();
    let warning_items = generated.warnings;
    let registration_ident = format_ident!(
        "__RWG_NATIVE_MODULE_{}",
        module_ident.to_string().to_uppercase(),
    );

    Ok(quote! {
        #module

        const _: () = {
            #(#warning_items)*
        };

        const _: () = {
            struct __RwgModule;

            impl #facade::__native::ModuleDef for __RwgModule {
                fn declare<'js>(declarations: &#facade::__native::Declarations<'js>)
                    -> #facade::__native::Result<()>
                {
                    #(declarations.declare(#export_names)?;)*
                    Ok(())
                }

                fn evaluate<'js>(
                    ctx: &#facade::__native::Ctx<'js>,
                    exports: &#facade::__native::Exports<'js>,
                ) -> #facade::__native::Result<()> {
                    #(exports.export(#export_names_again, #export_values)?;)*
                    Ok(())
                }
            }

            fn __rwg_declare<'js>(
                ctx: #facade::__native::Ctx<'js>,
                name: &str,
            ) -> #facade::__native::Result<#facade::__native::Module<'js, #facade::__native::Declared>> {
                #facade::__native::Module::declare_def::<__RwgModule, _>(ctx, name)
            }

            #[#facade::__native::linkme::distributed_slice(#facade::__native::NATIVE_MODULES)]
            #[linkme(crate = #facade::__native::linkme)]
            static #registration_ident: #facade::__native::NativeModuleRegistration =
                #facade::__native::NativeModuleRegistration {
                    name: #module_name_lit,
                    origin: concat!(module_path!(), "::", stringify!(#module_ident)),
                    declare: __rwg_declare,
                };
        };
    })
}

fn parse_options(attr: TokenStream2) -> syn::Result<Options> {
    let mut options = Options::default();
    if attr.is_empty() {
        return Ok(options);
    }
    let parser = syn::meta::parser(|meta| {
        if meta.path.is_ident("name") {
            options.name = Some(meta.value()?.parse()?);
            Ok(())
        } else if meta.path.is_ident("warn_skipped_generics") {
            let value: LitBool = meta.value()?.parse()?;
            options.warn_skipped_generics = Some(value.value);
            Ok(())
        } else {
            Err(meta.error("expected `name` or `warn_skipped_generics`"))
        }
    });
    syn::parse::Parser::parse2(parser, attr)?;
    Ok(options)
}

fn facade_path(span: Span) -> syn::Result<TokenStream2> {
    Ok(
        match crate_name("rwg").map_err(|error| syn::Error::new(span, error.to_string()))? {
            FoundCrate::Itself => quote!(::rwg),
            FoundCrate::Name(name) => {
                let ident = Ident::new(&name, span);
                quote!(::#ident)
            }
        },
    )
}

struct Export {
    name: LitStr,
    value: TokenStream2,
}

#[derive(Default)]
struct Generated {
    items: Vec<Item>,
    exports: Vec<Export>,
    warnings: Vec<TokenStream2>,
}

fn generate_module(
    items: &mut [Item],
    module_path: TokenStream2,
    facade: &TokenStream2,
    warn: bool,
) -> syn::Result<Generated> {
    let mut result = Generated::default();
    let mut classes = HashMap::<String, ItemStruct>::new();
    let mut impls = HashMap::<String, Vec<ItemImpl>>::new();

    for item in items.iter() {
        match item {
            Item::Struct(item) if public(&item.vis) && !skipped(item.attrs.as_slice()) => {
                if has_generics(&item.generics.params) {
                    push_warning(&mut result, warn, &item.ident, "generic struct");
                } else {
                    classes.insert(item.ident.to_string(), item.clone());
                }
            }
            Item::Impl(item) if item.trait_.is_none() => {
                if let Some(name) = impl_name(item) {
                    impls.entry(name).or_default().push(item.clone());
                }
            }
            _ => {}
        }
    }

    let class_names = classes.keys().cloned().collect::<HashSet<_>>();

    for item in items.iter() {
        if let Item::Fn(function) = item
            && public(&function.vis)
            && !skipped(&function.attrs)
        {
            if has_generics(&function.sig.generics.params) {
                push_warning(&mut result, warn, &function.sig.ident, "generic function");
                continue;
            }
            validate_function(&function.sig, false)?;
            let name = LitStr::new(&function.sig.ident.to_string(), function.sig.ident.span());
            let (item, value) = function_export(function, &module_path, facade, &class_names)?;
            result.items.push(item);
            result.exports.push(Export { name, value });
        }
    }

    for (name, strukt) in classes {
        let class_impls = impls.remove(&name).unwrap_or_default();
        let generated = class_items(
            &strukt,
            &class_impls,
            facade,
            &class_names,
            warn,
            &mut result,
        )?;
        result.items.extend(generated);
        let ident = &strukt.ident;
        result.exports.push(Export {
            name: LitStr::new(&name, ident.span()),
            value: quote! {
                <#module_path::#ident as #facade::__native::JsClass>::constructor(ctx)?
                    .ok_or_else(|| #facade::__native::Error::new_into_js_message(
                        stringify!(#ident), "constructor", "exported class has no public new()",
                    ))?
            },
        });
    }

    for item in items.iter_mut() {
        let Item::Mod(module) = item else { continue };
        if !public(&module.vis) || skipped(&module.attrs) {
            continue;
        }
        let Some((_, nested_items)) = module.content.as_mut() else {
            return Err(syn::Error::new_spanned(
                module,
                "exported modules must be inline modules",
            ));
        };
        let nested_ident = module.ident.clone();
        let nested_path = quote!(#module_path::#nested_ident);
        let nested = generate_module(nested_items, nested_path, facade, warn)?;
        nested_items.extend(nested.items);
        result.warnings.extend(nested.warnings);
        result.exports.push(Export {
            name: LitStr::new(&nested_ident.to_string(), nested_ident.span()),
            value: namespace_value(&nested.exports, facade),
        });
    }

    for item in items.iter_mut() {
        strip_rwg_attributes(item);
    }

    Ok(result)
}

fn namespace_value(exports: &[Export], facade: &TokenStream2) -> TokenStream2 {
    let names = exports.iter().map(|export| export.name.clone());
    let values = exports.iter().map(|export| export.value.clone());
    quote! {{
        let namespace = #facade::__native::Object::new(ctx.clone())?;
        #(namespace.set(#names, #values)?;)*
        namespace
    }}
}

fn class_items(
    strukt: &ItemStruct,
    impls: &[ItemImpl],
    facade: &TokenStream2,
    class_names: &HashSet<String>,
    warn: bool,
    generated: &mut Generated,
) -> syn::Result<Vec<Item>> {
    let ident = &strukt.ident;
    let mut constructor = None;
    let mut methods = Vec::new();
    let mut statics = Vec::new();

    for block in impls {
        for item in &block.items {
            let ImplItem::Fn(method) = item else { continue };
            if !public(&method.vis) || skipped(&method.attrs) {
                continue;
            }
            if has_generics(&method.sig.generics.params) {
                push_warning(generated, warn, &method.sig.ident, "generic method");
                continue;
            }
            validate_function(&method.sig, true)?;
            if method.sig.ident == "new" && !has_receiver(&method.sig) {
                constructor = Some(method.clone());
            } else if has_receiver(&method.sig) {
                methods.push(method.clone());
            } else {
                statics.push(method.clone());
            }
        }
    }

    let Some(constructor) = constructor else {
        return Err(syn::Error::new_spanned(
            ident,
            "an exported class requires a public, non-generic `new` associated function",
        ));
    };

    let constructor_closure = associated_closure(ident, &constructor.sig, facade, class_names)?;
    let method_defs = methods
        .iter()
        .map(|method| {
            let name = LitStr::new(&method.sig.ident.to_string(), method.sig.ident.span());
            let closure = method_closure(ident, &method.sig, facade, class_names)?;
            Ok(quote! {
                prototype.set(#name, #facade::__native::Function::new(ctx.clone(), #closure)?)?;
            })
        })
        .collect::<syn::Result<Vec<_>>>()?;
    let static_defs = statics
        .iter()
        .map(|method| {
            let name = LitStr::new(&method.sig.ident.to_string(), method.sig.ident.span());
            let closure = associated_closure(ident, &method.sig, facade, class_names)?;
            Ok(quote! {
                constructor.set(#name, #facade::__native::Function::new(ctx.clone(), #closure)?)?;
            })
        })
        .collect::<syn::Result<Vec<_>>>()?;

    let field_defs = public_fields(strukt)?
        .into_iter()
        .map(|(field, ty)| {
            let name = LitStr::new(&field.to_string(), field.span());
            Ok(quote! {
                prototype.prop(
                    #name,
                    #facade::__native::Accessor::from(
                        |this: #facade::__native::This<#facade::__native::Class<#ident>>|
                            -> #facade::__native::Result<_>
                        {
                            let this = this.0.try_borrow()?;
                            Ok(#facade::__native::Bridge(this.#field.clone()))
                        }
                    ).set(
                        |this: #facade::__native::This<#facade::__native::Class<#ident>>,
                         value: #facade::__native::Bridge<#ty>|
                            -> #facade::__native::Result<()>
                        {
                            this.0.try_borrow_mut()?.#field = value.0;
                            Ok(())
                        }
                    ).enumerable(),
                )?;
            })
        })
        .collect::<syn::Result<Vec<_>>>()?;

    let tokens = quote! {
        impl<'js> #facade::__native::Trace<'js> for #ident {
            fn trace<'a>(&self, _tracer: #facade::__native::Tracer<'a, 'js>) {}
        }

        unsafe impl<'js> #facade::__native::JsLifetime<'js> for #ident {
            type Changed<'to> = #ident;
        }

        impl<'js> #facade::__native::JsClass<'js> for #ident {
            const NAME: &'static str = stringify!(#ident);
            type Mutable = #facade::__native::Writable;

            fn prototype(
                ctx: &#facade::__native::Ctx<'js>,
            ) -> #facade::__native::Result<Option<#facade::__native::Object<'js>>> {
                let prototype = #facade::__native::Object::new(ctx.clone())?;
                #(#field_defs)*
                #(#method_defs)*
                Ok(Some(prototype))
            }

            fn constructor(
                ctx: &#facade::__native::Ctx<'js>,
            ) -> #facade::__native::Result<Option<#facade::__native::Constructor<'js>>> {
                let constructor = #facade::__native::Constructor::new_class::<#ident, _, _>(
                    ctx.clone(), #constructor_closure,
                )?;
                #(#static_defs)*
                Ok(Some(constructor))
            }
        }

        impl<'js> #facade::__native::IntoJs<'js> for #ident {
            fn into_js(
                self,
                ctx: &#facade::__native::Ctx<'js>,
            ) -> #facade::__native::Result<#facade::__native::JsValue<'js>> {
                Ok(#facade::__native::Class::instance(ctx.clone(), self)?.into_value())
            }
        }
    };
    let file: syn::File = syn::parse2(tokens)?;
    Ok(file.items)
}

fn function_export(
    function: &ItemFn,
    module_path: &TokenStream2,
    facade: &TokenStream2,
    classes: &HashSet<String>,
) -> syn::Result<(Item, TokenStream2)> {
    let closure = free_closure(&function.sig, facade, classes)?;
    let helper = format_ident!("__rwg_export_{}", function.sig.ident);
    let item = syn::parse2(quote! {
        #[doc(hidden)]
        pub(crate) fn #helper<'js>(
            ctx: &#facade::__native::Ctx<'js>,
        ) -> #facade::__native::Result<#facade::__native::Function<'js>> {
            #facade::__native::Function::new(ctx.clone(), #closure)
        }
    })?;
    Ok((item, quote!(#module_path::#helper(ctx)?)))
}

struct Params {
    declarations: Vec<TokenStream2>,
    setup: Vec<TokenStream2>,
    calls: Vec<TokenStream2>,
}

fn params(
    sig: &Signature,
    facade: &TokenStream2,
    classes: &HashSet<String>,
) -> syn::Result<Params> {
    let mut result = Params {
        declarations: Vec::new(),
        setup: Vec::new(),
        calls: Vec::new(),
    };
    let mut has_context = false;
    for input in &sig.inputs {
        let FnArg::Typed(argument) = input else {
            if let FnArg::Receiver(receiver) = input
                && receiver.attrs.iter().any(is_context)
            {
                return Err(syn::Error::new_spanned(
                    receiver,
                    "context cannot annotate self",
                ));
            }
            continue;
        };
        let Pat::Ident(pattern) = argument.pat.as_ref() else {
            return Err(syn::Error::new_spanned(
                &argument.pat,
                "exported parameters require simple identifiers",
            ));
        };
        let name = &pattern.ident;
        if let Some(attr) = argument.attrs.iter().find(|a| is_context(a)) {
            if has_context || argument.attrs.iter().filter(|a| is_context(a)).count() != 1 {
                return Err(syn::Error::new_spanned(
                    attr,
                    "only one #[context] is allowed per function",
                ));
            }
            if !matches!(&*argument.ty, Type::Reference(r) if r.mutability.is_none()) {
                return Err(syn::Error::new_spanned(
                    &argument.ty,
                    "expected a shared reference to rwg::Call",
                ));
            }
            has_context = true;
            // QuickJS supplies Ctx without consuming a positional argument.
            result
                .declarations
                .push(quote!(#name: #facade::__native::Ctx<'_>));
            result
                .setup
                .push(quote!(let #name = #facade::__native::call(&#name)?;));
            result.calls.push(quote!(&#name));
            continue;
        }
        match argument.ty.as_ref() {
            Type::Reference(reference) => {
                let inner = reference.elem.as_ref();
                if is_str(inner) {
                    result
                        .declarations
                        .push(quote!(#name: #facade::__native::Bridge<String>));
                    result.calls.push(quote!(#name.0.as_str()));
                } else if let Some(class) = type_name(inner).filter(|name| classes.contains(name)) {
                    let class = Ident::new(&class, inner.span());
                    result
                        .declarations
                        .push(quote!(#name: #facade::__native::Class<#class>));
                    let borrowed = format_ident!("__rwg_borrow_{}", name);
                    if reference.mutability.is_some() {
                        result
                            .setup
                            .push(quote!(let mut #borrowed = #name.try_borrow_mut()?;));
                        result.calls.push(quote!(&mut *#borrowed));
                    } else {
                        result
                            .setup
                            .push(quote!(let #borrowed = #name.try_borrow()?;));
                        result.calls.push(quote!(&*#borrowed));
                    }
                } else if reference.mutability.is_some() {
                    return Err(syn::Error::new_spanned(
                        reference,
                        "mutable reference parameters are only supported for exported classes",
                    ));
                } else {
                    result
                        .declarations
                        .push(quote!(#name: #facade::__native::Bridge<#inner>));
                    result.calls.push(quote!(&#name.0));
                }
            }
            ty => {
                result
                    .declarations
                    .push(quote!(#name: #facade::__native::Bridge<#ty>));
                result.calls.push(quote!(#name.0));
            }
        }
    }
    Ok(result)
}

fn free_closure(
    sig: &Signature,
    facade: &TokenStream2,
    classes: &HashSet<String>,
) -> syn::Result<TokenStream2> {
    let name = &sig.ident;
    let params = params(sig, facade, classes)?;
    let declarations = params.declarations;
    let setup = params.setup;
    let calls = params.calls;
    if setup.is_empty() {
        Ok(quote!(|#(#declarations),*| #facade::__native::Bridge(#name(#(#calls),*))))
    } else {
        Ok(
            quote!(|#(#declarations),*| -> #facade::__native::Result<_> {
                #(#setup)*
                Ok(#facade::__native::Bridge(#name(#(#calls),*)))
            }),
        )
    }
}

fn associated_closure(
    class: &Ident,
    sig: &Signature,
    facade: &TokenStream2,
    classes: &HashSet<String>,
) -> syn::Result<TokenStream2> {
    let name = &sig.ident;
    let params = params(sig, facade, classes)?;
    let declarations = params.declarations;
    let setup = params.setup;
    let calls = params.calls;
    let call = quote!(#class::#name(#(#calls),*));
    let wrapped = quote!(#facade::__native::Bridge(#call));
    if setup.is_empty() {
        Ok(quote!(|#(#declarations),*| #wrapped))
    } else {
        Ok(
            quote!(|#(#declarations),*| -> #facade::__native::Result<_> {
                #(#setup)*
                Ok(#wrapped)
            }),
        )
    }
}

fn method_closure(
    class: &Ident,
    sig: &Signature,
    facade: &TokenStream2,
    classes: &HashSet<String>,
) -> syn::Result<TokenStream2> {
    let receiver = sig
        .receiver()
        .ok_or_else(|| syn::Error::new_spanned(sig, "expected method receiver"))?;
    if receiver.reference.is_none() {
        return Err(syn::Error::new_spanned(
            receiver,
            "exported methods must use &self or &mut self",
        ));
    }
    let mutable = receiver.mutability.is_some();
    let name = &sig.ident;
    let params = params(sig, facade, classes)?;
    let declarations = params.declarations;
    let setup = params.setup;
    let calls = params.calls;
    let borrow = if mutable {
        quote!(let mut this = this.0.try_borrow_mut()?;)
    } else {
        quote!(let this = this.0.try_borrow()?;)
    };
    Ok(quote!(
        |this: #facade::__native::This<#facade::__native::Class<#class>>, #(#declarations),*|
            -> #facade::__native::Result<_>
        {
            #(#setup)*
            #borrow
            Ok(#facade::__native::Bridge(this.#name(#(#calls),*)))
        }
    ))
}

fn public_fields(strukt: &ItemStruct) -> syn::Result<Vec<(Ident, Type)>> {
    match &strukt.fields {
        syn::Fields::Named(fields) => Ok(fields
            .named
            .iter()
            .filter(|field| public(&field.vis))
            .map(|field| (field.ident.clone().unwrap(), field.ty.clone()))
            .collect()),
        syn::Fields::Unit => Ok(Vec::new()),
        syn::Fields::Unnamed(_) => Err(syn::Error::new_spanned(
            strukt,
            "exported tuple structs are not supported",
        )),
    }
}

fn validate_function(sig: &Signature, method: bool) -> syn::Result<()> {
    if sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "async exports are not supported yet",
        ));
    }
    if sig.variadic.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "variadic exports are not supported",
        ));
    }
    if !method && has_receiver(sig) {
        return Err(syn::Error::new_spanned(
            sig,
            "free function cannot have a receiver",
        ));
    }
    if matches!(sig.output, ReturnType::Type(_, ref ty) if matches!(ty.as_ref(), Type::ImplTrait(_)))
    {
        return Err(syn::Error::new_spanned(
            &sig.output,
            "impl Trait returns are not supported",
        ));
    }
    Ok(())
}

fn push_warning(generated: &mut Generated, enabled: bool, ident: &Ident, kind: &str) {
    if !enabled {
        return;
    }
    let message = LitStr::new(
        &format!(
            "rwg::es_module skipped public {kind} `{ident}`; generic exports are not supported"
        ),
        ident.span(),
    );
    generated.warnings.push(quote! {
        const _: () = {
            #[deprecated(note = #message)]
            const __RWG_SKIPPED_GENERIC: () = ();
            let _ = __RWG_SKIPPED_GENERIC;
        };
    });
}

fn strip_context(sig: &mut Signature) {
    for input in &mut sig.inputs {
        if let FnArg::Typed(argument) = input {
            argument.attrs.retain(|attribute| !is_context(attribute));
        }
    }
}

fn strip_rwg_attributes(item: &mut Item) {
    let attrs = match item {
        Item::Const(v) => &mut v.attrs,
        Item::Enum(v) => &mut v.attrs,
        Item::Fn(v) => {
            strip_context(&mut v.sig);
            &mut v.attrs
        }
        Item::Impl(v) => &mut v.attrs,
        Item::Mod(v) => &mut v.attrs,
        Item::Static(v) => &mut v.attrs,
        Item::Struct(v) => &mut v.attrs,
        Item::Type(v) => &mut v.attrs,
        _ => return,
    };
    attrs.retain(|attribute| !is_skip(attribute));

    if let Item::Impl(block) = item {
        for item in &mut block.items {
            if let ImplItem::Fn(method) = item {
                strip_context(&mut method.sig);
                method.attrs.retain(|attribute| !is_skip(attribute));
            }
        }
    }
}

fn skipped(attrs: &[Attribute]) -> bool {
    attrs.iter().any(is_skip)
}

fn is_skip(attribute: &Attribute) -> bool {
    attribute.path().is_ident("rwg")
        && attribute
            .meta
            .require_list()
            .ok()
            .is_some_and(|list| list.tokens.to_string() == "skip")
}

fn is_context(attribute: &Attribute) -> bool {
    matches!(&attribute.meta, syn::Meta::Path(path) if path.is_ident("context"))
}

fn public(visibility: &Visibility) -> bool {
    matches!(visibility, Visibility::Public(_))
}
fn has_receiver(sig: &Signature) -> bool {
    sig.receiver().is_some()
}
fn has_generics(params: &syn::punctuated::Punctuated<GenericParam, syn::token::Comma>) -> bool {
    !params.is_empty()
}

fn impl_name(item: &ItemImpl) -> Option<String> {
    type_name(&item.self_ty)
}

fn type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => path
            .segments
            .last()
            .map(|segment| segment.ident.to_string()),
        _ => None,
    }
}

fn is_str(ty: &Type) -> bool {
    type_name(ty).as_deref() == Some("str")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bare_context_is_recognized() {
        assert!(is_context(&syn::parse_quote!(#[context])));
        assert!(!is_context(&syn::parse_quote!(#[other::context])));
        assert!(!is_context(&syn::parse_quote!(#[context(value)])));
    }

    #[test]
    fn rejects_duplicate_context_and_invalid_receivers() {
        for signature in [
            "fn f(#[context] a: &Call, #[context] b: &Call)",
            "fn f(#[context] #[context] a: &Call)",
            "fn f(#[context] call: Call)",
            "fn f(#[context] call: &mut Call)",
            "fn f(#[context] &self)",
        ] {
            let sig: Signature = syn::parse_str(signature).unwrap();
            assert!(
                params(&sig, &quote!(::rwg), &HashSet::new()).is_err(),
                "{signature}"
            );
        }
    }
}
