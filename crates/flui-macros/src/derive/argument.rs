//! Codegen for `#[derive(Argument)]` (ADR-0526 §1): an enum of variants without fields, as an argument that
//! is one of their names, those its `Inspect` shows.

use proc_macro2::TokenStream;
use quote::quote;
use syn::ext::IdentExt;
use syn::{Data, DeriveInput};

use crate::hygiene::local;

/// Expand `#[derive(Argument)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let refused = |at: &dyn quote::ToTokens| {
        syn::Error::new_spanned(
            at,
            "#[derive(Argument)] requires an enum of variants without fields, of which a call names one: a \
             field of another type is opened with `#[argument(parse, like = \"…\")]`",
        )
    };
    let Data::Enum(data) = &input.data else {
        return Err(refused(&input.ident));
    };
    if let Some(variant) = data
        .variants
        .iter()
        .find(|variant| !variant.fields.is_empty())
    {
        return Err(refused(variant));
    }
    if data.variants.is_empty() {
        return Err(refused(&input.ident));
    }

    let widgets = crate::runtime_path::Runtime::Widgets.resolve(input.ident.span())?;
    let arguments = quote!(#widgets::arguments);
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let variants: Vec<_> = data.variants.iter().map(|variant| &variant.ident).collect();
    let names: Vec<String> = variants
        .iter()
        .map(|variant| variant.unraw().to_string())
        .collect();
    let given = local("given");
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #arguments::Argument for #name #ty_generics #where_clause {
            type Bound = #arguments::NoBounds;
            type Choice = Self;

            fn kind() -> #arguments::ArgumentKind {
                #arguments::variants(&[#(#names),*])
            }

            fn read(#given: #arguments::Value<'_>) -> ::core::result::Result<Self, #arguments::ArgumentError> {
                match #arguments::name_in(#given) {
                    #(::core::option::Option::Some(#names) => ::core::result::Result::Ok(Self::#variants),)*
                    _ => ::core::result::Result::Err(::core::default::Default::default()),
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;

    #[test]
    fn a_type_without_plain_variants_is_refused() {
        let refused: [DeriveInput; 3] = [
            parse_quote!(
                struct S;
            ),
            parse_quote!(
                enum E {
                    A,
                    B(u32),
                }
            ),
            parse_quote!(
                enum E {}
            ),
        ];
        for input in refused {
            let error = match expand(&input) {
                Ok(_) => panic!("BUG: it expands"),
                Err(error) => error.to_string(),
            };
            assert!(
                error.contains("requires an enum of variants without fields"),
                "{error}"
            );
        }
    }
}
