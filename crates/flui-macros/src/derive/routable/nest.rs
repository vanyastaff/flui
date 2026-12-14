//! The items `#[derive(Routable)]` generates for its `#[nest]` variants
//! (ADR-0443 §1): one marker type and one `Nest<Marker>` impl per variant,
//! `__nest_site`, and `From<Child>` where one variant alone nests a child
//! type with no prefix parameter.
//!
//! The `Nest` trait is keyed by the variant's marker, not by the child type,
//! so two variants that nest one child type give two impls rather than one
//! impl written twice (E0119).

use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use syn::ext::IdentExt;
use syn::{Ident, Path};

use super::{Child, Route, joins};
use crate::hygiene::local;

/// What the `#[nest]` variants add to the expansion.
pub(super) struct Generated {
    /// `fn __nest_site`, inside `impl Routable`; empty without a `#[nest]`
    /// variant, which keeps the trait's default.
    pub(super) nest_site: TokenStream,
    /// The markers, the `Nest` impls and the `From` impls, beside it.
    pub(super) impls: TokenStream,
}

pub(super) fn generate(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> Generated {
    let nests: Vec<&Route<'_>> = routes
        .iter()
        .filter(|route| route.child.is_some())
        .collect();
    if nests.is_empty() {
        return Generated {
            nest_site: TokenStream::new(),
            impls: TokenStream::new(),
        };
    }
    // A `match self` over one variant's arms needs a fallback only when
    // another variant exists: a fallback no value reaches is a warning.
    let others = (routes.len() > nests.len()).then(|| quote!(_ => ::core::option::Option::None,));
    let nest_impls = nests
        .iter()
        .map(|route| nest_impl(name, route, routes.len() > 1, widgets));
    let sites = nests.iter().map(|route| {
        let variant = &route.variant.ident;
        let marker = marker(name, route);
        let label = variant.unraw().to_string();
        quote! {
            Self::#variant { .. } => ::core::option::Option::Some(
                #widgets::__derive::NestSite::of::<#marker>(self, #label),
            ),
        }
    });
    let froms = nests
        .iter()
        .filter(|route| route.fields.is_empty() && only_nest_of_its_child(route, &nests))
        .map(|route| from_impl(name, route, widgets));
    Generated {
        nest_site: quote! {
            fn __nest_site(&self) -> ::core::option::Option<#widgets::__derive::NestSite<Self>> {
                match self {
                    #(#sites)*
                    #others
                }
            }
        },
        impls: quote! {
            #(#nest_impls)*
            #(#froms)*
        },
    }
}

/// The marker of a `#[nest]` variant: an empty enum, so it names the
/// variant in a type and is never built.
fn marker(name: &Ident, route: &Route<'_>) -> Ident {
    format_ident!(
        "__{}{}Nest",
        name.unraw(),
        route.variant.ident.unraw(),
        span = proc_macro2::Span::mixed_site()
    )
}

/// The child of a `#[nest]` route.
fn child<'r, 'a>(route: &'r Route<'a>) -> &'r Child<'a> {
    route
        .child
        .as_ref()
        .expect("BUG: a `#[nest]` route that expands has its child")
}

/// `enum Marker {}` and `impl Nest<Marker> for Name`.
fn nest_impl(name: &Ident, route: &Route<'_>, fallback: bool, widgets: &Path) -> TokenStream {
    let variant = &route.variant.ident;
    let marker = marker(name, route);
    let Child { member, ty } = child(route);
    let child_binding = local("child");
    let replacement = local("replacement");
    let idents = route.fields.iter().map(|field| field.ident);
    let of_variant = quote!(Self::#variant { #(#idents,)* .. });
    let with_child = quote!(Self::#variant { #member: #child_binding, .. });
    let joins = joins(route);
    let clones = route.fields.iter().map(|field| {
        let ident = field.ident;
        quote!(#ident: ::core::clone::Clone::clone(#ident))
    });
    let fallback = fallback.then(|| quote!(_ => ::core::option::Option::None,));
    quote! {
        #[doc(hidden)]
        enum #marker {}

        #[automatically_derived]
        impl #widgets::__derive::Nest<#marker> for #name {
            type Child = #ty;

            fn child(&self) -> ::core::option::Option<&#ty> {
                match self {
                    #with_child => ::core::option::Option::Some(::core::ops::Deref::deref(#child_binding)),
                    #fallback
                }
            }

            fn with_child(&self, #replacement: #ty) -> ::core::option::Option<Self> {
                match self {
                    #of_variant => {
                        ::core::option::Option::Some(Self::#variant {
                            #(#clones,)*
                            #member: #widgets::__derive::Nested::new(#replacement),
                        })
                    }
                    #fallback
                }
            }

            fn prefix(&self) -> ::core::option::Option<#widgets::__derive::RoutePath> {
                match self {
                    #of_variant => {
                        ::core::option::Option::Some(#widgets::__derive::RoutePath::root() #(#joins)*)
                    }
                    #fallback
                }
            }
        }
    }
}

/// Whether no other `#[nest]` variant holds `route`'s child type, compared
/// by its spelling: a second spelling of one type gives two `From` impls,
/// which rustc reports as conflicting.
fn only_nest_of_its_child(route: &Route<'_>, nests: &[&Route<'_>]) -> bool {
    let spelling = |route: &Route<'_>| {
        let ty = child(route).ty;
        quote!(#ty).to_string()
    };
    let own = spelling(route);
    nests.iter().filter(|other| spelling(other) == own).count() == 1
}

/// `impl From<Child> for Name`, for a variant with no prefix parameter.
fn from_impl(name: &Ident, route: &Route<'_>, widgets: &Path) -> TokenStream {
    let variant = &route.variant.ident;
    let Child { member, ty } = child(route);
    let value = local("child");
    quote! {
        #[automatically_derived]
        impl ::core::convert::From<#ty> for #name {
            fn from(#value: #ty) -> Self {
                Self::#variant { #member: #widgets::__derive::Nested::new(#value) }
            }
        }
    }
}
