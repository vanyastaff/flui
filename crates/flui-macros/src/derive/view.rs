//! Codegen for `#[derive(StatelessView)]` and `#[derive(StatefulView)]`.
//!
//! The author implements the typed authoring trait (`StatelessView`, or
//! `StatefulView` with its `ViewState`); the derive writes the object-safe
//! `impl View` that mounts the matching element:
//!
//! ```rust,ignore
//! #[derive(Clone, StatelessView)]
//! struct Greeting { name: String }
//!
//! impl StatelessView for Greeting {
//!     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
//!         Text::new(&self.name)
//!     }
//! }
//! ```
//!
//! `#[view(...)]` fills the rest of `View` from the type itself: `inspect` on
//! the type forwards `View::inspect` to its `Inspect`, `key` on a field makes
//! that field the view's `View::key`, and `site` on a field returns that field
//! from `View::creation_site`. `View::declared_at` answers the line of the
//! derive. A view skips the rebuild of an equal view, by its `PartialEq` where
//! it has one (ADR-0412) and else field by field (ADR-0448), and
//! `always_rebuild` on the type declines that.

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt as _;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{Attribute, Data, DeriveInput, Field, GenericParam, Ident, Member, parse_quote};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;
use crate::runtime_path::Runtime;

/// The authoring trait a view type implements, and so the element it mounts.
#[derive(Clone, Copy)]
pub(crate) enum ViewKind {
    Stateless,
    Stateful,
}

impl ViewKind {
    /// The trait the author implements by hand.
    fn authoring_trait(self) -> &'static str {
        match self {
            Self::Stateless => "StatelessView",
            Self::Stateful => "StatefulView",
        }
    }

    /// The element type a view of this kind mounts, as `flui_view::element` names it.
    fn element_type(self) -> &'static str {
        match self {
            Self::Stateless => "StatelessElement",
            Self::Stateful => "StatefulElement",
        }
    }

    /// The `ElementKind` constructor that mounts a view of this kind.
    fn element_constructor(self) -> &'static str {
        match self {
            Self::Stateless => "stateless",
            Self::Stateful => "stateful",
        }
    }
}

/// A field `#[view(...)]` marks, as `self.<member>` reads it.
struct MarkedField<'a> {
    member: Member,
    field: &'a Field,
}

/// What `#[view(...)]` says about a type and its fields.
struct ViewAttrs<'a> {
    /// `#[view(inspect)]` on the type.
    inspect: bool,
    /// `#[view(always_rebuild)]` on the type: the derive leaves
    /// `should_skip_rebuild` at the trait's default.
    always_rebuild: bool,
    /// The field marked `#[view(key)]`.
    key: Option<MarkedField<'a>>,
    /// The field marked `#[view(site)]`.
    site: Option<MarkedField<'a>>,
}

impl<'a> ViewAttrs<'a> {
    /// Read `#[view(...)]` from the type and its fields. Every refusal is
    /// recorded before any is reported, so one build shows them all.
    fn parse(input: &'a DeriveInput) -> syn::Result<Self> {
        Refusals::collect(|refusals| {
            let mut attrs = Self {
                inspect: false,
                always_rebuild: false,
                key: None,
                site: None,
            };
            refuse_unread(input, &["view"], refusals);
            for attr in view_attributes(&input.attrs) {
                parse_entries(
                    attr,
                    "`inspect` or `always_rebuild`",
                    refusals,
                    |meta, _| {
                        let (flag, name) = if is_named(&meta.path, "inspect") {
                            (&mut attrs.inspect, "inspect")
                        } else if is_named(&meta.path, "always_rebuild") {
                            (&mut attrs.always_rebuild, "always_rebuild")
                        } else {
                            return Err(meta.error(
                            "expected `inspect` or `always_rebuild`; `key` and `site` mark a field",
                        ));
                        };
                        if std::mem::replace(flag, true) {
                            return Err(meta.error(format!("`{name}` is given twice")));
                        }
                        Ok(())
                    },
                );
            }
            match &input.data {
                Data::Struct(data) => {
                    for (field, member) in data.fields.iter().zip(data.fields.members()) {
                        for attr in view_attributes(&field.attrs) {
                            parse_entries(attr, "`key` or `site`", refusals, |meta, _| {
                                let (slot, name) = if is_named(&meta.path, "key") {
                                    (&mut attrs.key, "key")
                                } else if is_named(&meta.path, "site") {
                                    (&mut attrs.site, "site")
                                } else {
                                    return Err(meta.error(
                                        "expected `key` or `site`; `inspect` and `always_rebuild` go on the type",
                                    ));
                                };
                                let marked_field = MarkedField {
                                    member: member.clone(),
                                    field,
                                };
                                mark(slot, name, &meta, marked_field)
                            });
                        }
                    }
                }
                Data::Enum(data) => {
                    for variant in &data.variants {
                        refuse_outside_a_struct(
                            view_attributes(&variant.attrs)
                                .chain(field_attributes(&variant.fields)),
                            refusals,
                        );
                    }
                }
                Data::Union(data) => {
                    refuse_outside_a_struct(
                        data.fields
                            .named
                            .iter()
                            .flat_map(|field| view_attributes(&field.attrs)),
                        refusals,
                    );
                }
            }
            Ok(attrs)
        })
    }
}

/// Record the one field that carries `#[view(<name>)]`.
fn mark<'a>(
    slot: &mut Option<MarkedField<'a>>,
    name: &str,
    meta: &ParseNestedMeta<'_>,
    marked_field: MarkedField<'a>,
) -> syn::Result<()> {
    match slot {
        Some(earlier) if earlier.member == marked_field.member => {
            return Err(meta.error(format!("`{name}` is given twice for the field")));
        }
        Some(_) => {
            return Err(meta.error(format!("only one field can be marked `#[view({name})]`")));
        }
        None => {}
    }
    *slot = Some(marked_field);
    Ok(())
}

fn view_attributes(attrs: &[Attribute]) -> impl Iterator<Item = &Attribute> {
    named(attrs, "view")
}

fn field_attributes(fields: &syn::Fields) -> impl Iterator<Item = &Attribute> {
    fields
        .iter()
        .flat_map(|field| view_attributes(&field.attrs))
}

/// A view reads its key and its site from `self.<field>`, which only a struct has:
/// `#[view(...)]` on an enum's variant, on a variant's field or on a union's field is refused.
fn refuse_outside_a_struct<'a>(
    attrs: impl Iterator<Item = &'a Attribute>,
    refusals: &mut Refusals,
) {
    for attr in attrs {
        refusals.push(syn::Error::new_spanned(
            attr,
            "`#[view(...)]` marks a field of a struct; an enum's variants and a union's fields \
             take none",
        ));
    }
}

/// Expand a view derive into the `impl View` of `kind`.
pub(crate) fn expand(input: &DeriveInput, kind: ViewKind) -> syn::Result<TokenStream> {
    // Attribute errors come before the runtime path, so they do not depend on
    // the consumer's manifest.
    let attrs = ViewAttrs::parse(input)?;
    let span = input.ident.span();
    let runtime = Runtime::View.resolve(span)?;
    let ident = &input.ident;
    let authoring_trait = format_ident!("{}", kind.authoring_trait());
    let element_constructor = format_ident!("{}", kind.element_constructor());
    let element_type = format_ident!("{}", kind.element_type());

    // The type's own generics and where clause carry over. `Self: <authoring trait>` is what
    // the element constructor needs; stated here, a missing `impl StatelessView for T` is
    // reported as that at the derive, not as an unsatisfied bound inside the element types.
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let mut where_clause = where_clause.cloned().unwrap_or_else(|| parse_quote!(where));
    where_clause
        .predicates
        .push(parse_quote!(Self: #runtime::#authoring_trait));

    let mut methods = TokenStream::new();
    if attrs.inspect || attrs.key.is_some() || attrs.site.is_some() {
        let foundation = Runtime::Foundation.resolve(span)?;
        if attrs.inspect {
            let out = local("out");
            methods.extend(quote! {
                fn inspect(&self, #out: &mut #foundation::inspect::Fields<'_>) {
                    <Self as #foundation::inspect::Inspect>::inspect(self, #out);
                }
            });
        }
        if let Some(MarkedField { member, field }) = &attrs.key {
            let ty = &field.ty;
            // A key type the view's parameters decide is a key only for some of them, so the
            // view is a `View` for those. A concrete type needs no bound: the call below
            // already fails for one that is not a key.
            let parameters: Vec<&Ident> = input
                .generics
                .params
                .iter()
                .filter_map(|param| match param {
                    GenericParam::Type(param) => Some(&param.ident),
                    GenericParam::Const(param) => Some(&param.ident),
                    GenericParam::Lifetime(_) => None,
                })
                .collect();
            if mentions_param(ty, &parameters) {
                where_clause
                    .predicates
                    .push(parse_quote!(#ty: #foundation::AsViewKey));
            }
            let this = receiver();
            // Spanned at the field's type, where a type that is not a key is reported.
            let key = quote_spanned! {ty.span()=>
                <#ty as #foundation::AsViewKey>::as_view_key(&#this.#member)
            };
            methods.extend(quote! {
                fn key(&self) -> ::core::option::Option<&dyn #foundation::ViewKey> {
                    #key
                }
            });
        }
        if let Some(MarkedField { member, .. }) = &attrs.site {
            methods.extend(quote! {
                fn creation_site(&self) -> #foundation::CreationSite {
                    self.#member
                }
            });
        }
    }

    // Expanded here, `here` names the line of the derive: where the view's type is written.
    methods.extend(quote! {
        fn declared_at(&self) -> #runtime::__private::CreationSite {
            #runtime::__private::CreationSite::here()
        }
    });

    // A view type with `PartialEq` skips the rebuild of an equal view by it (ADR-0412); one
    // without compares field by field (ADR-0448). Both lookups resolve at the derive's type:
    // `ByPartialEq` where the type is `PartialEq`, else each field's `ByViewValue`
    // or `Opaque` (which rebuilds). A type with parameters is `PartialEq`, and a field of a
    // parameter's type compares, only where the type's own bounds say so, since the impl is
    // written for every parameter those bounds admit. An enum has no fields to name here and
    // compares only by its `PartialEq`. `#[view(always_rebuild)]` leaves `should_skip_rebuild` at
    // the trait's default and says so.
    if attrs.always_rebuild {
        methods.extend(quote! {
            fn uncompared(&self) -> ::core::option::Option<&'static str> {
                #runtime::__equal::NAMED.then_some("always_rebuild")
            }
        });
    } else {
        let this = receiver();
        let prev = local("prev");
        let (fields, uncompared) = match &input.data {
            Data::Struct(data) => {
                let compared: Vec<TokenStream> = data
                    .fields
                    .members()
                    .map(|member| {
                        quote! {
                            (&&#runtime::__equal::Field(&#this.#member, &#prev.#member)).same()
                                == ::core::option::Option::Some(true)
                        }
                    })
                    .collect();
                let named = data.fields.members().map(|member| {
                    let name = member_name(&member);
                    quote! {
                        if !(&&#runtime::__equal::Field(&#this.#member, &#this.#member)).compares() {
                            return ::core::option::Option::Some(#name);
                        }
                    }
                });
                let uncompared = quote! {
                    #(#named)*
                    ::core::option::Option::None
                };
                // A view with no fields builds from what the framework tracks alone.
                // With two or more fields, check `compares()` on every field before running any
                // `same()`: each `compares()` returns a constant `bool` without reading values, so
                // one opaque field folds the whole conjunction to `false` without comparing
                // earlier fields.
                let fields = if compared.is_empty() {
                    quote! { true }
                } else if compared.len() == 1 {
                    quote! { #(#compared)&&* }
                } else {
                    let all_compare = data.fields.members().map(|member| {
                        quote! {
                            (&&#runtime::__equal::Field(&#this.#member, &#this.#member)).compares()
                        }
                    });
                    quote! { #(#all_compare)&&* && #(#compared)&&* }
                };
                (fields, uncompared)
            }
            Data::Enum(_) | Data::Union(_) => (
                quote! { false },
                quote! { ::core::option::Option::Some("enum") },
            ),
        };
        methods.extend(quote! {
            fn should_skip_rebuild(&self, #prev: &Self) -> bool {
                #[allow(
                    unused_imports,
                    reason = "each lookup uses one of its traits, by the type it compares"
                )]
                use #runtime::__equal::{
                    ByPartialEq as _, ByViewValue as _, Opaque as _,
                    UncomparedView as _,
                };
                match (&#runtime::__equal::Pair(#this, #prev)).whole() {
                    ::core::option::Option::Some(equal) => equal,
                    ::core::option::Option::None => #fields,
                }
            }

            fn uncompared(&self) -> ::core::option::Option<&'static str> {
                #[allow(
                    unused_imports,
                    reason = "each lookup uses one of its traits, by the type it compares"
                )]
                use #runtime::__equal::{
                    ByPartialEq as _, ByViewValue as _, Opaque as _,
                    UncomparedView as _,
                };
                if !#runtime::__equal::NAMED
                    || (&#runtime::__equal::Pair(#this, #this)).compares()
                {
                    return ::core::option::Option::None;
                }
                #uncompared
            }
        });
    }

    // The image's table names each concrete view type (ADR-0394 §2); a generic one has no single
    // instance to name, and its elements are adopted by the view their parent hands them.
    let adopter_entry = input.generics.params.is_empty().then(|| {
        quote! {
            #runtime::__adopter_entry!(#ident, #runtime::element::#element_type<#ident>);
        }
    });

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #runtime::View for #ident #ty_generics
        #where_clause
        {
            #runtime::__adopt_element!(#runtime::element::#element_type<Self>);

            fn create_element(self: ::std::rc::Rc<Self>) -> #runtime::element::ElementKind {
                #runtime::element::ElementKind::#element_constructor(self)
            }

            #methods
        }

        #adopter_entry
    })
}

/// The field as a person writes it: `label`, `0`.
fn member_name(member: &Member) -> String {
    match member {
        Member::Named(name) => name.unraw().to_string(),
        Member::Unnamed(position) => position.index.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;
    use crate::refusals::assert_refused;

    #[test]
    fn a_misplaced_view_attribute_is_refused_with_its_place() {
        let cases: [(&str, DeriveInput, &str); 17] = [
            (
                "site on the type",
                parse_quote! { #[view(site)] struct V { site: CreationSite } },
                "expected `inspect` or `always_rebuild`; `key` and `site` mark a field",
            ),
            (
                "key on the type",
                parse_quote! { #[view(key)] struct V { key: UniqueKey } },
                "expected `inspect` or `always_rebuild`; `key` and `site` mark a field",
            ),
            (
                "inspect on a field",
                parse_quote! { struct V { #[view(inspect)] site: CreationSite } },
                "expected `key` or `site`; `inspect` and `always_rebuild` go on the type",
            ),
            (
                "two sites",
                parse_quote! { struct V(#[view(site)] CreationSite, #[view(site)] CreationSite); },
                "only one field can be marked `#[view(site)]`",
            ),
            (
                "two keys",
                parse_quote! { struct V { #[view(key)] a: UniqueKey, #[view(key)] b: UniqueKey } },
                "only one field can be marked `#[view(key)]`",
            ),
            (
                "one site twice",
                parse_quote! { struct V { #[view(site, site)] site: CreationSite } },
                "`site` is given twice for the field",
            ),
            (
                "one key twice",
                parse_quote! { struct V { #[view(key)] #[view(key)] key: UniqueKey } },
                "`key` is given twice for the field",
            ),
            (
                "inspect twice",
                parse_quote! { #[view(inspect)] #[view(inspect)] struct V; },
                "`inspect` is given twice",
            ),
            (
                "always_rebuild twice",
                parse_quote! { #[view(always_rebuild, always_rebuild)] struct V; },
                "`always_rebuild` is given twice",
            ),
            (
                "always_rebuild on a field",
                parse_quote! { struct V { #[view(always_rebuild)] site: CreationSite } },
                "expected `key` or `site`; `inspect` and `always_rebuild` go on the type",
            ),
            (
                "a variant's field",
                parse_quote! { enum V { A { #[view(site)] site: CreationSite } } },
                "marks a field of a struct",
            ),
            (
                "a variant's key",
                parse_quote! { enum V { A { #[view(key)] key: UniqueKey } } },
                "marks a field of a struct",
            ),
            (
                "a variant",
                parse_quote! { enum V { #[view(inspect)] A } },
                "marks a field of a struct",
            ),
            (
                "a union's field",
                parse_quote! { union V { #[view(site)] site: CreationSite } },
                "marks a field of a struct",
            ),
            (
                "spelled with a raw identifier on a variant",
                parse_quote! { enum V { #[r#view(inspect)] A } },
                "marks a field of a struct",
            ),
            (
                "an empty list on the type",
                parse_quote! { #[view()] struct V; },
                "the list is empty; expected `inspect` or `always_rebuild`",
            ),
            (
                "an empty list on a field",
                parse_quote! { struct V { #[view()] site: CreationSite } },
                "the list is empty; expected `key` or `site`",
            ),
        ];
        for (case, input, expected) in cases {
            for kind in [ViewKind::Stateless, ViewKind::Stateful] {
                let error = match expand(&input, kind) {
                    Ok(_) => panic!("BUG: `{case}` expands"),
                    Err(error) => error.to_string(),
                };
                assert!(error.contains(expected), "{case}: {error}");
            }
        }
    }

    #[test]
    fn an_entry_reads_the_same_spelled_raw() {
        let input: DeriveInput = parse_quote! {
            #[view(r#inspect, r#always_rebuild)]
            struct V {
                #[view(r#key)]
                a: UniqueKey,
                #[r#view(r#site)]
                b: CreationSite,
            }
        };
        let attrs = ViewAttrs::parse(&input).expect("BUG: the view's attributes read");
        assert!(attrs.inspect);
        assert!(attrs.always_rebuild);
        let a: Member = parse_quote!(a);
        let b: Member = parse_quote!(b);
        assert!(
            attrs
                .key
                .is_some_and(|marked_field| marked_field.member == a)
        );
        assert!(
            attrs
                .site
                .is_some_and(|marked_field| marked_field.member == b)
        );
    }

    #[test]
    fn every_refusal_of_a_views_attributes_is_reported_in_one_build() {
        let input: DeriveInput = parse_quote! {
            #[view(inspect, inspect)]
            struct V<#[view(site)] T> {
                call: fn(#[view(key)] T),
                #[view(key, key)]
                a: UniqueKey,
                #[view(site)]
                b: CreationSite,
                #[view(site)]
                c: CreationSite,
                #[view()]
                d: u8,
                #[view(nonsense = 1, key)]
                e: UniqueKey,
            }
        };
        assert_refused(
            expand(&input, ViewKind::Stateless),
            &[
                "`#[view]` does nothing here",
                "`#[view]` does nothing here",
                "`inspect` is given twice",
                "`key` is given twice for the field",
                "only one field can be marked `#[view(site)]`",
                "the list is empty; expected `key` or `site`",
                "expected `key` or `site`; `inspect` and `always_rebuild` go on the type",
                "only one field can be marked `#[view(key)]`",
            ],
        );
    }
}
