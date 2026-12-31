//! `#[derive(Observable)]`: a value whose fields are bits of its source (ADR-0549 §2).
//!
//! For a non-generic struct with named fields, emits:
//!
//! - one `const FIELD_<NAME>: &'static FieldOf<Self, T>` per field, at the field's visibility, its
//!   bit in declaration order (a raw identifier such as `r#type` becomes `FIELD_TYPE`);
//! - `impl Observable`, whose `changed_fields` compares every field with `!=`, and counts a
//!   field marked `#[observable(uncompared)]` as changed in every comparison;
//! - a trait `<Type>Fields`, at the struct's visibility and implemented for `Model<Type>`, with
//!   one method per field, `fn name(self) -> Field<Type, T>`. A field less visible than its
//!   struct has its constant alone, since a trait's methods are as visible as the trait, and so
//!   does a field whose name a method of `Model` already answers ([`MODEL_METHODS`]).
//!
//! Every compared field must be `PartialEq` (the generated `!=` says so at the field). Refused
//! with a compile error: a 65th field (a field set carries 64 bits), tuple and unit structs,
//! enums and unions, and generic structs.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt as _;
use syn::{Data, DeriveInput, Fields, Ident, Type, Visibility};

use super::attribute::{named, parse_entries};
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;

/// A field set carries this many fields.
const MAX_FIELDS: usize = 64;

/// The names `Model<Type>` already answers as methods: its inherent methods, the methods of
/// `ModelWriteExt` and of `ViewValue`, which `flui_view::prelude` imports, and the methods with a
/// receiver of the traits `Model` implements and the blanket traits every `'static` type does.
/// A field of one of these names has its constant alone: a method of `<Type>Fields` would be
/// shadowed by, or ambiguous with, the method of `Model`. The change that gives `Model` another
/// method adds it here.
pub(crate) const MODEL_METHODS: &[&str] = &[
    // inherent
    "field",
    "read",
    "with",
    "peek",
    "detach",
    "try_read",
    "try_with",
    "slot",
    // `ModelWriteExt`
    "set",
    "update",
    "set_if_changed",
    // `ViewValue`
    "same",
    // `Clone`, `PartialEq`, `Debug`
    "clone",
    "clone_from",
    "eq",
    "ne",
    "fmt",
    // `Hash`
    "hash",
    // blanket
    "into",
    "try_into",
    "borrow",
    "borrow_mut",
    "to_owned",
    "clone_into",
    "type_id",
];

/// One field of the struct, as the derive writes for it.
struct Entry<'a> {
    name: &'a Ident,
    ty: &'a Type,
    vis: &'a Visibility,
    constant: Ident,
    index: u32,
    uncompared: bool,
}

/// How visible a field or a struct is, coarsely: a field below its struct's rank has no
/// accessor on the struct's trait.
fn rank(vis: &Visibility) -> u8 {
    match vis {
        Visibility::Public(_) => 2,
        Visibility::Restricted(_) => 1,
        Visibility::Inherited => 0,
    }
}

pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let ident = &input.ident;
    // Every refusal is recorded before any is reported, so one build shows them all.
    let entries = Refusals::collect(|refusals| {
        if !input.generics.params.is_empty() {
            refusals.push(syn::Error::new_spanned(
                &input.generics,
                "Observable cannot be derived for a generic type: a model's fields are bits of \
                 one concrete type",
            ));
        }

        let fields = match &input.data {
            Data::Struct(data) => match &data.fields {
                Fields::Named(named) => &named.named,
                Fields::Unnamed(_) | Fields::Unit => {
                    return Err(syn::Error::new_spanned(
                        ident,
                        "Observable can only be derived for a struct with named fields",
                    ));
                }
            },
            Data::Enum(_) | Data::Union(_) => {
                return Err(syn::Error::new_spanned(
                    ident,
                    "Observable can only be derived for a struct",
                ));
            }
        };
        let mut entries = Vec::with_capacity(fields.len());
        for (index, field) in fields.iter().enumerate() {
            let name = field
                .ident
                .as_ref()
                .expect("BUG: Fields::Named yields only named fields");
            if index == MAX_FIELDS {
                refusals.push(syn::Error::new_spanned(
                    name,
                    format!(
                        "a model carries {MAX_FIELDS} fields: this is field {}; split the model, \
                         or make a group of fields a model of its own",
                        index + 1
                    ),
                ));
            }
            let mut uncompared = false;
            for attr in named(&field.attrs, "observable") {
                parse_entries(attr, "`uncompared`", refusals, |meta, _| {
                    if meta.path.is_ident("uncompared") {
                        uncompared = true;
                        Ok(())
                    } else {
                        Err(meta.error("expected `uncompared`"))
                    }
                });
            }
            // `unraw` so `r#type` names `FIELD_TYPE`, not the invalid `FIELD_R#TYPE`.
            let constant = format_ident!("FIELD_{}", name.unraw().to_string().to_uppercase());
            entries.push(Entry {
                name,
                ty: &field.ty,
                vis: &field.vis,
                constant,
                index: u32::try_from(index).unwrap_or(u32::MAX),
                uncompared,
            });
        }
        Ok(entries)
    })?;

    // Shape errors above are reported before the runtime path is needed, so they do not depend
    // on the consumer's manifest.
    let runtime = crate::runtime_path::Runtime::View.resolve(ident.span())?;

    let consts = entries.iter().map(|entry| {
        let Entry {
            name,
            ty,
            vis,
            constant,
            index,
            ..
        } = entry;
        let doc = format!("The field `{}` (bit {index}).", name.unraw());
        let model = local("model");
        let any = local("any");
        quote_spanned! {name.span()=>
            #[doc = #doc]
            #vis const #constant: &'static #runtime::FieldOf<Self, #ty> = &#runtime::FieldOf::new(
                #index,
                |#model: &Self| &#model.#name,
                |#model: &mut Self| &mut #model.#name,
                |#any: &dyn ::core::any::Any| {
                    <dyn ::core::any::Any>::downcast_ref::<Self>(#any).map(|#model| &#model.#name)
                },
            );
        }
    });

    // The parameter and the local of the generated `changed_fields`.
    let old = local("old");
    let changed = local("changed");
    let this = receiver();
    let diffs = entries.iter().map(|entry| {
        let Entry { name, constant, .. } = entry;
        if entry.uncompared {
            quote! {
                #changed = #changed.union(Self::#constant.mask());
            }
        } else {
            // Spanned at the field, so a field that is not `PartialEq` is reported there.
            quote_spanned! {name.span()=>
                if #this.#name != #old.#name {
                    #changed = #changed.union(Self::#constant.mask());
                }
            }
        }
    });

    let struct_rank = rank(&input.vis);
    let accessors: Vec<&Entry<'_>> = entries
        .iter()
        .filter(|entry| rank(entry.vis) >= struct_rank)
        .filter(|entry| !MODEL_METHODS.contains(&entry.name.unraw().to_string().as_str()))
        .collect();
    let trait_ident = format_ident!("{}Fields", ident);
    let trait_doc = format!(
        "The fields of a `Model<{ident}>`, one method each: `model.name()` is \
         `model.field({ident}::FIELD_NAME)`."
    );
    let declarations = accessors.iter().map(|entry| {
        let Entry {
            name, ty, constant, ..
        } = entry;
        let doc = format!(
            "The field `{}`, as [`{ident}::{constant}`] names it.",
            name.unraw()
        );
        quote_spanned! {name.span()=>
            #[doc = #doc]
            fn #name(self) -> #runtime::Field<#ident, #ty>;
        }
    });
    let definitions = accessors.iter().map(|entry| {
        let Entry {
            name, ty, constant, ..
        } = entry;
        quote_spanned! {name.span()=>
            fn #name(self) -> #runtime::Field<#ident, #ty> {
                #runtime::Model::field(self, #ident::#constant)
            }
        }
    });
    let vis = &input.vis;

    Ok(quote! {
        #[automatically_derived]
        impl #ident {
            #(#consts)*
        }

        #[automatically_derived]
        impl #runtime::Observable for #ident {
            fn changed_fields(&self, #old: &Self) -> #runtime::FieldMask<Self> {
                let mut #changed = #runtime::FieldMask::NONE;
                #(#diffs)*
                #changed
            }
        }

        #[doc = #trait_doc]
        #vis trait #trait_ident {
            #(#declarations)*
        }

        #[automatically_derived]
        impl #trait_ident for #runtime::Model<#ident> {
            #(#definitions)*
        }
    })
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;
    use crate::refusals::assert_refused;

    // The positive path (constants, `changed_fields`, the accessor trait, `r#type` →
    // `FIELD_TYPE`) is exercised from a consuming crate's tests: expansion resolves the runtime
    // path from the consuming manifest, which this crate lacks.
    fn error_of(input: DeriveInput) -> String {
        match expand(&input) {
            Ok(_) => panic!("BUG: expected the derive to refuse this input"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn tuple_structs_enums_and_generics_are_refused_with_named_reasons() {
        let tuple: DeriveInput = parse_quote! { struct T(u32, u32); };
        assert!(error_of(tuple).contains("struct with named fields"));
        let unit: DeriveInput = parse_quote! { struct U; };
        assert!(error_of(unit).contains("struct with named fields"));
        let en: DeriveInput = parse_quote! { enum E { A, B } };
        assert!(error_of(en).contains("only be derived for a struct"));
        let generic: DeriveInput = parse_quote! { struct G<T> { value: T } };
        assert!(error_of(generic).contains("cannot be derived for a generic type"));
    }

    #[test]
    fn every_refusal_of_a_model_is_reported_in_one_build() {
        let input: DeriveInput = parse_quote! { struct S<T>(T); };
        assert_refused(
            expand(&input),
            &[
                "cannot be derived for a generic type",
                "can only be derived for a struct with named fields",
            ],
        );
    }

    #[test]
    fn a_misspelled_observable_entry_is_refused() {
        let input: DeriveInput = parse_quote! {
            struct S { #[observable(uncomparable)] a: u32 }
        };
        assert!(error_of(input).contains("expected `uncompared`"));
    }

    #[test]
    fn a_struct_of_more_than_64_fields_is_refused_at_its_65th() {
        let fields = (0..65).map(|index| format_ident!("f{index}"));
        let input: DeriveInput = parse_quote! { struct S { #(#fields: u8),* } };
        let error = error_of(input);
        assert!(error.contains("a model carries 64 fields"), "{error}");
        assert!(error.contains("field 65"), "{error}");
    }
}
