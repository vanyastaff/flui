//! The items `#[derive(Routable)]` generates for its `#[nest]` variants
//! (ADR-0443 §1): one marker type and one `Nest<Marker>` impl per variant,
//! `__nest_site`, `Branched` for a type of nests alone (§4), and
//! `From<Child>` for a variant with no prefix parameter whose child type no
//! other variant nests (see [`only_nest_of_its_child`]).
//!
//! The `Nest` trait is keyed by the variant's marker, not by the child type,
//! so two variants that nest one child type give two impls rather than one
//! impl written twice (E0119).

use proc_macro2::TokenStream;
use quote::{format_ident, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{Ident, Path, Type, TypePath};

use super::{Child, Route, joins, nest_value};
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
    let from_impls = nests
        .iter()
        .filter(|route| route.fields.is_empty() && only_nest_of_its_child(route, &nests))
        .map(|route| from_impl(name, route, widgets));
    let branched = (routes.len() == nests.len()).then(|| branched_impl(name, &nests, widgets));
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
            #(#from_impls)*
            #branched
        },
    }
}

/// The marker of a `#[nest]` variant: an empty enum, so it names the
/// variant in a type and is never built.
pub(super) fn marker(name: &Ident, route: &Route<'_>) -> Ident {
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
    let clones: Vec<TokenStream> = route
        .fields
        .iter()
        .map(|field| {
            let ident = field.ident;
            quote!(#ident: ::core::clone::Clone::clone(#ident))
        })
        .collect();
    let replaced = nest_value(
        route,
        &clones,
        &quote!(#widgets::__derive::nested::<Self, #marker>(#replacement)),
    );
    let fallback = fallback.then(|| quote!(_ => ::core::option::Option::None,));
    let same_prefix = same_prefix(route, fallback.is_some());
    // The child type is spelled here, so one with a branch that is no nest is
    // reported on the field.
    let branch = route.branches.then(|| {
        quote_spanned! {ty.span()=>
            fn branch(&self) -> ::core::option::Option<usize> {
                <Self as #widgets::__derive::Nest<#marker>>::child(self)
                    .map(<#ty as #widgets::__derive::Branched>::branch)
            }
        }
    });
    quote! {
        #[doc(hidden)]
        enum #marker {}

        #[automatically_derived]
        #[doc(hidden)]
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
                    #of_variant => ::core::option::Option::Some(#replaced),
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

            #same_prefix

            #branch
        }
    }
}

/// `fn same_prefix`: the prefix parameters compared, with nothing to compare in a
/// prefix that has none.
fn same_prefix(route: &Route<'_>, fallback: bool) -> TokenStream {
    let variant = &route.variant.ident;
    let other = local("other");
    let side = |prefix: &str| {
        let bind = |(place, field): (usize, &super::RouteField<'_>)| {
            let (ident, bound) = (field.ident, local(&format!("{prefix}_{place}")));
            quote!(#ident: #bound)
        };
        let bound: Vec<TokenStream> = route.fields.iter().enumerate().map(bind).collect();
        quote!(Self::#variant { #(#bound,)* .. })
    };
    let (own, theirs) = (side("own"), side("theirs"));
    let equal = (0..route.fields.len()).map(|place| {
        let own = local(&format!("own_{place}"));
        let theirs = local(&format!("theirs_{place}"));
        quote!(&& #own == #theirs)
    });
    let fallback = fallback.then(|| quote!(_ => false,));
    quote! {
        fn same_prefix(&self, #other: &Self) -> bool {
            match (self, #other) {
                (#own, #theirs) => true #(#equal)*,
                #fallback
            }
        }
    }
}

/// Whether no other `#[nest]` variant holds `route`'s child type.
///
/// A macro sees spellings, not types, so two child types are taken as one
/// when their names are: the last path segment with its arguments, which
/// `SettingsRoute` and `crate::SettingsRoute` share. Two types of one name
/// from two modules then get no `From`, and the push names the variant. A
/// spelling this cannot see through, an alias, gives two `From` impls of one
/// type, which rustc refuses (E0119) at the second variant's field.
fn only_nest_of_its_child(route: &Route<'_>, nests: &[&Route<'_>]) -> bool {
    let own = type_name(child(route).ty);
    nests
        .iter()
        .filter(|other| type_name(child(other).ty) == own)
        .count()
        == 1
}

/// The name `ty` is compared by: its last path segment, `r#` dropped, with
/// that segment's arguments; the whole spelling for a type that is not a
/// plain path.
fn type_name(ty: &Type) -> String {
    match ty {
        Type::Path(TypePath {
            qself: None, path, ..
        }) => match path.segments.last() {
            Some(last) => {
                let arguments = &last.arguments;
                format!("{}{}", last.ident.unraw(), quote!(#arguments))
            }
            None => quote!(#ty).to_string(),
        },
        Type::Group(group) => type_name(&group.elem),
        Type::Paren(paren) => type_name(&paren.elem),
        _ => quote!(#ty).to_string(),
    }
}

/// `impl From<Child> for Name`, for a variant with no prefix parameter,
/// spanned at the child type so that a conflict names the field.
fn from_impl(name: &Ident, route: &Route<'_>, widgets: &Path) -> TokenStream {
    let marker = marker(name, route);
    let ty = child(route).ty;
    let value = local("child");
    let built = nest_value(
        route,
        &[],
        &quote!(#widgets::__derive::nested::<Self, #marker>(#value)),
    );
    quote_spanned! {ty.span()=>
        #[automatically_derived]
        impl ::core::convert::From<#ty> for #name {
            fn from(#value: #ty) -> Self {
                #built
            }
        }
    }
}

/// `impl Branched for Name`, for a type of `#[nest]` variants alone: what
/// `#[nest("…", branches)]` over it asks for (ADR-0443 §4).
fn branched_impl(name: &Ident, nests: &[&Route<'_>], widgets: &Path) -> TokenStream {
    let arms = nests.iter().enumerate().map(|(branch, route)| {
        let variant = &route.variant.ident;
        quote!(Self::#variant { .. } => #branch,)
    });
    quote! {
        #[automatically_derived]
        impl #widgets::__derive::Branched for #name {
            fn branch(&self) -> usize {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}
