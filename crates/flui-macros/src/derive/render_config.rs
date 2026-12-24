//! Codegen for `#[derive(RenderConfig)]` (ADR-0521 §6).
//!
//! Each field of the struct states with `#[affects(..)]` what a change of it marks. The generated
//! `update` swaps each field that differs into the shown configuration and joins their marks;
//! what was replaced is left in the next configuration, for the caller to drop.
//!
//! A field without the attribute is refused, and so is one whose type names a cell or a lock:
//! what is written through one changes the configuration with nothing marked. The derive reads
//! the written type, so a cell behind an alias or inside another type is not seen.

use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::visit::Visit;
use syn::{
    Attribute, Data, DeriveInput, Field, GenericParam, Ident, Member,
    ParenthesizedGenericArguments, Path, TypeFnPtr, parse_quote, spanned::Spanned,
};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;

/// What the one entry of `#[affects(..)]` names.
const EFFECTS: &str = "`none`, `layout`, `paint`, `layer`, `semantics` or `by = path`";

/// The types with a `&self` write in the standard library, `parking_lot` and `flui-foundation`.
const CELLS: [&str; 25] = [
    "AtomicBool",
    "AtomicI8",
    "AtomicI16",
    "AtomicI32",
    "AtomicI64",
    "AtomicIsize",
    "AtomicPtr",
    "AtomicU8",
    "AtomicU16",
    "AtomicU32",
    "AtomicU64",
    "AtomicUsize",
    "Cell",
    "CrossThreadMutex",
    "CrossThreadReentrantMutex",
    "FairMutex",
    "LazyCell",
    "LazyLock",
    "Mutex",
    "OnceCell",
    "OnceLock",
    "ReentrantMutex",
    "RefCell",
    "RwLock",
    "UnsafeCell",
];

/// The modules those types are reached through: `table::Cell` is another type.
const CELL_MODULES: [&str; 4] = ["atomic", "cell", "parking_lot", "sync"];

/// What a change of a field marks.
enum Affects {
    /// The `RenderUpdateImpact` constant of this name, for a field that differs.
    Constant(&'static str),
    /// What this function answers for the shown and the next value.
    By(Path),
}

/// Expand `#[derive(RenderConfig)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let fields = Refusals::collect(|refusals| {
        for attr in named(&input.attrs, "affects") {
            refusals.push(syn::Error::new_spanned(
                attr,
                "`#[affects(..)]` states what a change of one field marks; put it on the field",
            ));
        }
        refuse_unread(input, &["affects"], refusals);
        let Data::Struct(data) = &input.data else {
            return Err(syn::Error::new(
                input.ident.span(),
                "#[derive(RenderConfig)] requires a struct: a configuration is replaced field by field",
            ));
        };
        Ok(data
            .fields
            .iter()
            .zip(data.fields.members())
            .filter_map(|(field, member)| {
                refuse_cell(field, &member, refusals);
                Some((&field.ty, field_effect(field, &member, refusals)?, member))
            })
            .collect::<Vec<_>>())
    })?;

    // Shape errors above are reported before the runtime path is needed, so
    // they do not depend on the consumer's manifest.
    let rendering = crate::runtime_path::Runtime::Rendering.resolve(input.ident.span())?;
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
    let this = receiver();
    let next = local("next");
    let impact = local("impact");
    let mut updates = Vec::with_capacity(fields.len());
    for (ty, affects, member) in fields {
        let swap = quote! { ::core::mem::swap(&mut #this.#member, &mut #next.#member); };
        updates.push(match affects {
            Affects::Constant(constant) => {
                if mentions_param(ty, &type_params) {
                    where_clause
                        .predicates
                        .push(parse_quote!(#ty: ::core::cmp::PartialEq));
                }
                let constant = Ident::new(constant, proc_macro2::Span::call_site());
                // Spanned at the field's type: a field that cannot be compared is reported there.
                let differs = quote_spanned! {ty.span()=>
                    <#ty as ::core::cmp::PartialEq>::ne(&#this.#member, &#next.#member)
                };
                quote! {
                    if #differs {
                        #swap
                        #impact |= #rendering::RenderUpdateImpact::#constant;
                    }
                }
            }
            Affects::By(path) => {
                let answer = quote_spanned! {path.span()=>
                    #path(&#this.#member, &#next.#member)
                };
                quote! {
                    #impact |= #answer;
                    #swap
                }
            }
        });
    }
    let body = if updates.is_empty() {
        quote! {
            let _ = #next;
            #rendering::RenderUpdateImpact::NONE
        }
    } else {
        quote! {
            let mut #impact = #rendering::RenderUpdateImpact::NONE;
            #(#updates)*
            #impact
        }
    };

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #rendering::layout::RenderConfig for #name #ty_generics #where_clause {
            fn update(&mut self, #next: &mut Self) -> #rendering::RenderUpdateImpact {
                #body
            }
        }
    })
}

/// The name of a field in a refusal, its position in a tuple struct.
fn field_name(member: &Member) -> String {
    match member {
        Member::Named(ident) => ident.unraw().to_string(),
        Member::Unnamed(index) => index.index.to_string(),
    }
}

/// What a change of `field` marks, or `None` with the refusal recorded.
fn field_effect(field: &Field, member: &Member, refusals: &mut Refusals) -> Option<Affects> {
    let name = field_name(member);
    let mut given: Vec<(Affects, &Attribute)> = Vec::new();
    let mut marked = false;
    for attr in named(&field.attrs, "affects") {
        marked = true;
        let expected = format!("{EFFECTS} for field `{name}`");
        parse_entries(attr, &expected, refusals, |meta, _| {
            const CONSTANTS: [(&str, &str); 5] = [
                ("none", "NONE"),
                ("layout", "LAYOUT"),
                ("paint", "PAINT"),
                ("layer", "COMPOSITED_LAYER_UPDATE"),
                ("semantics", "SEMANTICS"),
            ];
            let affects = if is_named(&meta.path, "by") {
                Affects::By(meta.value()?.parse()?)
            } else if let Some((_, constant)) = CONSTANTS
                .iter()
                .find(|(effect, _)| is_named(&meta.path, effect))
            {
                Affects::Constant(constant)
            } else {
                return Err(meta.error(format!("field `{name}`: `#[affects(..)]` takes {EFFECTS}")));
            };
            given.push((affects, attr));
            Ok(())
        });
    }
    if !marked {
        refusals.push(syn::Error::new_spanned(
            // The name where there is one: a type can be long, and says nothing of the mistake.
            field
                .ident
                .as_ref()
                .map_or(&field.ty as &dyn ToTokens, |ident| ident as &dyn ToTokens),
            format!(
                "field `{name}` does not say what a change of it marks: add `#[affects(..)]` with \
                 {EFFECTS}"
            ),
        ));
        return None;
    }
    if let [_, (_, second), ..] = given.as_slice() {
        refusals.push(syn::Error::new_spanned(
            second,
            format!(
                "field `{name}` takes one entry of `#[affects(..)]`; a change that marks more is \
                 answered by a function, `by = path`"
            ),
        ));
        return None;
    }
    given.pop().map(|(affects, _)| affects)
}

/// Refuses a field whose written type names a cell or a lock.
fn refuse_cell(field: &Field, member: &Member, refusals: &mut Refusals) {
    let mut names = NamesCell(None);
    names.visit_type(&field.ty);
    let Some(cell) = names.0 else {
        return;
    };
    refusals.push(syn::Error::new_spanned(
        cell,
        format!(
            "field `{}` names a `{}`: what is written through it changes the configuration with \
             nothing marked; hold the value itself, which an update of the view replaces",
            field_name(member),
            cell.unraw(),
        ),
    ));
}

/// The first name of a cell or a lock in a type.
struct NamesCell<'a>(Option<&'a Ident>);

impl<'ast> Visit<'ast> for NamesCell<'ast> {
    fn visit_path(&mut self, path: &'ast Path) {
        let mut segments = path.segments.iter().rev().map(|segment| &segment.ident);
        if self.0.is_none()
            && let Some(name) = segments.next()
            && CELLS.iter().any(|cell| name.unraw() == cell)
            && segments
                .next()
                .is_none_or(|module| CELL_MODULES.iter().any(|known| module.unraw() == known))
        {
            self.0 = Some(name);
        }
        syn::visit::visit_path(self, path);
    }

    // What a function takes and returns is not held by the one who holds the function.
    fn visit_type_fn_ptr(&mut self, _: &'ast TypeFnPtr) {}

    fn visit_parenthesized_generic_arguments(&mut self, _: &'ast ParenthesizedGenericArguments) {}
}

#[cfg(test)]
mod tests {
    use syn::{Type, parse_quote};

    use super::*;
    use crate::refusals::assert_refused;

    /// Every refusal is made before the runtime crate is looked up, which this crate's own
    /// manifest does not name.
    #[test]
    fn every_refusal_of_a_configuration_is_reported_in_one_build() {
        let input: DeriveInput = parse_quote! {
            #[affects(paint)]
            struct S<#[affects(none)] T> {
                silent: f64,
                #[affects(colour)]
                unknown: f64,
                #[affects()]
                empty: f64,
                #[affects(layout, semantics)]
                both: f64,
                #[affects(paint)]
                #[affects(paint)]
                twice: f64,
                #[affects(by)]
                pathless: T,
                #[affects(paint = 1)]
                valued: f64,
            }
        };
        assert_refused(
            expand(&input),
            &[
                "put it on the field",
                "`#[affects]` does nothing here",
                "field `silent` does not say what a change of it marks",
                "field `unknown`: `#[affects(..)]` takes",
                "the list is empty; expected `none`",
                "field `both` takes one entry",
                "field `twice` takes one entry",
                "expected `=`",
                "expected `,`",
            ],
        );
    }

    #[test]
    fn a_field_whose_type_names_a_cell_is_refused() {
        for (written, cell) in [
            (parse_quote!(Cell<f64>), "`Cell`"),
            (parse_quote!(Rc<std::cell::RefCell<Vec<u8>>>), "`RefCell`"),
            (parse_quote!(Option<[r#OnceCell<u8>; 2]>), "`OnceCell`"),
            (parse_quote!(&'static AtomicBool), "`AtomicBool`"),
            (parse_quote!(std::sync::atomic::AtomicU32), "`AtomicU32`"),
            (parse_quote!(Arc<parking_lot::Mutex<u8>>), "`Mutex`"),
            (
                parse_quote!(Arc<CrossThreadMutex<u8>>),
                "`CrossThreadMutex`",
            ),
            (parse_quote!(Rc<dyn Holds<Item = Cell<u8>>>), "`Cell`"),
        ] {
            let ty: Type = written;
            let input: DeriveInput = parse_quote! { struct S(#[affects(paint)] #ty); };
            assert_refused(expand(&input), &[&format!("field `0` names a {cell}")]);
        }
    }

    #[test]
    fn a_type_that_only_sounds_like_a_cell_is_not_refused() {
        for written in [
            parse_quote!(TableCell),
            parse_quote!(AtomicNumber),
            parse_quote!(table::Cell),
            parse_quote!(cell::Position),
            parse_quote!(fn(&Cell<u8>)),
            parse_quote!(Rc<dyn Fn(&Cell<u8>)>),
        ] {
            let ty: Type = written;
            let input: DeriveInput = parse_quote! { struct S(#[affects(paint)] #ty); };
            // Accepted, it goes on to look for the runtime crate, which is not there.
            assert_refused(expand(&input), &["a direct `flui-rendering` dependency"]);
        }
    }

    #[test]
    fn a_shape_without_fields_to_swap_is_refused() {
        for input in [
            parse_quote! { enum E { A } },
            parse_quote! { union U { a: u8 } },
        ] {
            let input: DeriveInput = input;
            assert_refused(expand(&input), &["requires a struct"]);
        }
    }
}
