//! Codegen for `#[derive(ViewValue)]`.
//!
//! A struct is the same value when every field is, an enum when both values are the same variant
//! with the same fields. Each field is compared by its own `ViewValue`, called by the field's
//! type, so a field that is not one (a `RefCell`, a `Cell`, a lock, a closure) fails to compile
//! at that field (ADR-0448 §2). A field whose type names a type parameter adds
//! `FieldType: ViewValue` to the impl's `where` clause instead.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::{Data, DeriveInput, Fields, GenericParam, Ident, parse_quote, spanned::Spanned};

use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};

/// Expand `#[derive(ViewValue)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    // The shape is checked before the runtime path is needed, so the refusal does not depend
    // on the consumer's manifest.
    if let Data::Union(_) = &input.data {
        return Err(union_refused(input));
    }
    let view = crate::runtime_path::Runtime::View.resolve(input.ident.span())?;
    let name = &input.ident;
    let type_params: Vec<&Ident> = input
        .generics
        .params
        .iter()
        .filter_map(|param| match param {
            GenericParam::Type(param) => Some(&param.ident),
            _ => None,
        })
        .collect();
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let mut where_clause = where_clause.cloned().unwrap_or_else(|| parse_quote!(where));
    let mut bound = |fields: &Fields| {
        for field in fields {
            let ty = &field.ty;
            if mentions_param(ty, &type_params) {
                where_clause
                    .predicates
                    .push(parse_quote!(#ty: #view::ViewValue));
            }
        }
    };
    // `a` and `b` name one field of the two values; the call is spanned at the field's type,
    // where a type that is not a `ViewValue` is reported.
    let same = |fields: &Fields, a: &[TokenStream], b: &[TokenStream]| -> TokenStream {
        let calls: Vec<TokenStream> = fields
            .iter()
            .zip(a.iter().zip(b))
            .map(|(field, (a, b))| {
                let ty = &field.ty;
                quote_spanned! {ty.span()=> <#ty as #view::ViewValue>::same(#a, #b) }
            })
            .collect();
        if calls.is_empty() {
            quote! { true }
        } else {
            quote! { #(#calls)&&* }
        }
    };

    let this = receiver();
    let other = local("other");
    let body = match &input.data {
        Data::Struct(data) => {
            bound(&data.fields);
            let a: Vec<TokenStream> = data
                .fields
                .members()
                .map(|member| quote! { &#this.#member })
                .collect();
            let b: Vec<TokenStream> = data
                .fields
                .members()
                .map(|member| quote! { &#other.#member })
                .collect();
            same(&data.fields, &a, &b)
        }
        Data::Enum(data) => {
            let arms: Vec<TokenStream> = data
                .variants
                .iter()
                .map(|variant| {
                    bound(&variant.fields);
                    let variant_name = &variant.ident;
                    let members: Vec<_> = variant.fields.members().collect();
                    let a: Vec<Ident> = (0..members.len())
                        .map(|index| format_ident!("__flui_a{index}"))
                        .collect();
                    let b: Vec<Ident> = (0..members.len())
                        .map(|index| format_ident!("__flui_b{index}"))
                        .collect();
                    let body = same(
                        &variant.fields,
                        &a.iter().map(|a| quote! { #a }).collect::<Vec<_>>(),
                        &b.iter().map(|b| quote! { #b }).collect::<Vec<_>>(),
                    );
                    quote! {
                        (
                            Self::#variant_name { #(#members: #a),* },
                            Self::#variant_name { #(#members: #b),* },
                        ) => #body,
                    }
                })
                .collect();
            if data.variants.is_empty() {
                return Ok(quote! {
                    #[automatically_derived]
                    impl #impl_generics #view::ViewValue for #name #ty_generics #where_clause {
                        fn same(&self, _: &Self) -> bool {
                            match *self {}
                        }
                    }
                });
            }
            let unequal = (data.variants.len() > 1).then(|| quote! { _ => false, });
            quote! {
                match (#this, #other) {
                    #(#arms)*
                    #unequal
                }
            }
        }
        Data::Union(_) => return Err(union_refused(input)),
    };

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #view::ViewValue for #name #ty_generics #where_clause {
            #[inline]
            fn same(&self, #other: &Self) -> bool {
                #body
            }
        }
    })
}

/// The refusal of a union: which of its fields holds the value is not known.
fn union_refused(input: &DeriveInput) -> syn::Error {
    syn::Error::new(
        input.ident.span(),
        "#[derive(ViewValue)] requires a struct or an enum: a union's live field is unknown",
    )
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;

    /// A union is refused before the runtime crate is looked up, which this crate's own
    /// manifest does not name.
    #[test]
    fn a_union_is_refused() {
        let input: DeriveInput = parse_quote! { union U { a: u8, b: i8 } };
        let error = match expand(&input) {
            Ok(_) => panic!("BUG: a union expands"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("requires a struct or an enum"), "{error}");
    }
}
