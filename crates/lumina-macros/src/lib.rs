//! Procedural macros for the Lumina reactive engine.
//!
//! Currently provides `#[derive(Store)]`, which generates a typed field-lens
//! extension trait (`<StructName>StoreFields`) for `lumina::Store<T>`,
//! `lumina::StoreField<Root, T>`, and `lumina::OptionField<Root, T>`.

use proc_macro::TokenStream;
use quote::{format_ident, quote};
use syn::{
    Data, DeriveInput, Fields, GenericParam, Generics, Path, parse_macro_input, parse_quote,
};

/// Derives fine-grained reactive field lenses for a named struct.
///
/// For a struct `Todo { done: bool, title: String }`, this generates a trait
/// `TodoStoreFields` with the same visibility as `Todo`, implemented for
/// `Store<Todo>`, `StoreField<Root, Todo>`, and `OptionField<Root, Todo>`.
///
/// # Attributes
///
/// - `#[store(crate = path)]` on the struct: overrides the path to the `lumina`
///   crate (defaults to `::lumina`).
/// - `#[store(skip)]` on a field: omits generating a reactive lens method for
///   that field.
#[proc_macro_derive(Store, attributes(store))]
pub fn derive_store(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_store(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn parse_crate_path(attrs: &[syn::Attribute]) -> syn::Result<Path> {
    let mut crate_path: Option<Path> = None;
    for attr in attrs {
        if !attr.path().is_ident("store") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                let value = meta.value()?;
                let path: Path = value.parse()?;
                crate_path = Some(path);
                Ok(())
            } else {
                Err(meta.error("expected `#[store(crate = path)]`"))
            }
        })?;
    }
    Ok(crate_path.unwrap_or_else(|| parse_quote!(::lumina)))
}

fn field_is_skipped(attrs: &[syn::Attribute]) -> syn::Result<bool> {
    let mut skipped = false;
    for attr in attrs {
        if !attr.path().is_ident("store") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                skipped = true;
                Ok(())
            } else {
                Err(meta.error("expected `#[store(skip)]`"))
            }
        })?;
    }
    Ok(skipped)
}

fn add_static_bounds(generics: &Generics) -> Generics {
    let mut out = generics.clone();
    for param in &mut out.params {
        if let GenericParam::Type(ty_param) = param {
            ty_param.bounds.push(parse_quote!('static));
        }
    }
    out
}

fn expand_store(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    let crate_path = parse_crate_path(&input.attrs)?;
    let struct_ident = &input.ident;
    let vis = &input.vis;
    let trait_ident = format_ident!("{struct_ident}StoreFields");

    let named_fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => &fields.named,
            _ => {
                return Err(syn::Error::new_spanned(
                    struct_ident,
                    "`#[derive(Store)]` only supports structs with named fields",
                ));
            }
        },
        _ => {
            return Err(syn::Error::new_spanned(
                struct_ident,
                "`#[derive(Store)]` can only be derived on structs",
            ));
        }
    };

    let mut trait_methods = Vec::new();
    let mut impl_methods = Vec::new();

    for (raw_idx, field) in named_fields.iter().enumerate() {
        if field_is_skipped(&field.attrs)? {
            continue;
        }
        let Some(field_ident) = &field.ident else {
            continue;
        };
        let field_idx = u16::try_from(raw_idx).map_err(|_| {
            syn::Error::new_spanned(
                field_ident,
                "`#[derive(Store)]` supports at most 65,535 fields per struct",
            )
        })?;
        let field_ty = &field.ty;
        let doc = format!("Reactive lens for `{struct_ident}::{field_ident}`.");

        trait_methods.push(quote! {
            #[doc = #doc]
            fn #field_ident(&self) -> Self::Field<#field_ty>;
        });
        impl_methods.push(quote! {
            fn #field_ident(&self) -> Self::Field<#field_ty> {
                self.field(
                    #crate_path::PathSegment::Field(#field_idx),
                    |s| &s.#field_ident,
                    |s| &mut s.#field_ident,
                )
            }
        });
    }

    let bounded_generics = add_static_bounds(&input.generics);
    let (impl_generics, ty_generics, where_clause) = bounded_generics.split_for_impl();

    // Build generic parameter list prefixed with `__LuminaRoot: 'static` for
    // `StoreField<__LuminaRoot, S>` and `OptionField<__LuminaRoot, S>`.
    let mut root_generics = bounded_generics.clone();
    root_generics
        .params
        .insert(0, parse_quote!(__LuminaRoot: 'static));
    let (root_impl_generics, _, _) = root_generics.split_for_impl();

    let trait_doc = format!("Fine-grained reactive field lenses generated for `{struct_ident}`.");

    Ok(quote! {
        #[doc = #trait_doc]
        #vis trait #trait_ident #impl_generics #where_clause {
            /// Concrete lens type returned for each field (`StoreField` or `OptionField`).
            type Field<V: 'static>;
            #(#trait_methods)*
        }

        impl #impl_generics #trait_ident #ty_generics
            for #crate_path::Store<#struct_ident #ty_generics>
            #where_clause
        {
            type Field<V: 'static> = #crate_path::StoreField<#struct_ident #ty_generics, V>;
            #(#impl_methods)*
        }

        impl #root_impl_generics #trait_ident #ty_generics
            for #crate_path::StoreField<__LuminaRoot, #struct_ident #ty_generics>
            #where_clause
        {
            type Field<V: 'static> = #crate_path::StoreField<__LuminaRoot, V>;
            #(#impl_methods)*
        }

        impl #root_impl_generics #trait_ident #ty_generics
            for #crate_path::OptionField<__LuminaRoot, #struct_ident #ty_generics>
            #where_clause
        {
            type Field<V: 'static> = #crate_path::OptionField<__LuminaRoot, V>;
            #(#impl_methods)*
        }
    })
}
