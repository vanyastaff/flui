//! Codegen for `#[derive(Routable)]` (ADR-0330 §1, ADR-0443 §1).
//!
//! ```rust,ignore
//! #[derive(Routable, Clone, PartialEq)]
//! enum AppRoute {
//!     #[route("/")]
//!     Home,
//!     #[route("/note/:id")]
//!     Note { id: u32 },
//!     #[nest("/settings")]
//!     Settings(Nested<SettingsRoute>),
//! }
//! ```
//!
//! Each variant carries one `#[route("…")]` pattern or one
//! `#[nest("…")]` prefix. A `:name` segment fills the field `name`, which
//! prints through `Display` and parses through `FromStr`; every other segment
//! is literal text. A `#[nest]` variant's `Nested<C>` field holds the child
//! route, whose locations sit below the prefix. The derive checks the
//! patterns and prefixes at compile time (see [`pattern`]) and generates
//! `to_path` and `from_path`; `from_path` tries the patterns from the most
//! specific, so a literal segment wins over a parameter whatever the
//! declaration order, and then the prefixes, the longest first.
//!
//! The generated code names only `flui_widgets` items: the trait and the hidden
//! `__derive` helpers, which also carry `RoutePath`, `RoutePathRef` and
//! `RouteParseError`. A `#[nest]` variant's field is found by the last
//! segment of its type, `Nested<…>`: a macro sees spellings, not types.

mod nest;
mod pattern;

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::parse::Parser;
use syn::spanned::Spanned;
use syn::{Attribute, Data, DeriveInput, Fields, Ident, LitStr, Member, Path, Type, Variant};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics;
use crate::hygiene::{label, local};
use crate::refusals::Refusals;

use pattern::Segment;

/// One variant and its route: a `#[route]` pattern, or a `#[nest]` prefix
/// and the child below it.
struct Route<'a> {
    variant: &'a Variant,
    /// The pattern, or the prefix of a `#[nest]` variant.
    literal: LitStr,
    /// Whether `#[route(..., root)]` was specified on this variant.
    is_root: bool,
    /// The type a `#[route]` variant declares its page returns.
    returns: Option<Type>,
    /// Declarative alias patterns from `#[redirect("...")]` on `#[route]` variants.
    redirects: Vec<(LitStr, Vec<Segment>)>,
    segments: Vec<Segment>,
    /// Named fields other than the child, in declaration order; empty for a
    /// unit variant.
    fields: Vec<RouteField<'a>>,
    named: bool,
    kind: Kind,
    /// Whether a `#[nest]` variant keeps a stack per branch of its child:
    /// `#[nest("/prefix", branches)]`.
    branches: bool,
    /// The child of a `#[nest]` variant; `None` for a `#[route]` variant and
    /// for a `#[nest]` variant whose child was refused.
    child: Option<Child<'a>>,
}

/// The `Nested<C>` field of a `#[nest]` variant.
struct Child<'a> {
    /// The field: its name, or `0` in a tuple variant.
    member: Member,
    /// `C`, the child route type.
    ty: &'a Type,
}

struct RouteField<'a> {
    ident: &'a Ident,
    ty: &'a Type,
    /// The field's name without `r#`, as a `:name` parameter spells it.
    name: String,
    /// How a `#[query]` field reads the query; `None` for a path parameter.
    query: Option<QueryField<'a>>,
    /// Element type `T` when this field is bound by a `:..name` catch-all (`Vec<T>`).
    catch_all_item: Option<&'a Type>,
}

/// A field read from the location's query.
struct QueryField<'a> {
    /// The query key: the field's name, or its `rename`.
    key: String,
    /// Whether `key` is the one the author gave: false when anything of the
    /// field's `#[query]` was refused, so that the key is not compared with
    /// the other fields' keys.
    key_stated: bool,
    kind: QueryKind,
    /// The type one value parses as: `T` of `Option<T>` and `Vec<T>`, else
    /// the field's type.
    value: &'a Type,
}

#[derive(Clone, Copy)]
enum QueryKind {
    /// `Option<T>`: `None` without the key.
    Optional,
    /// `Vec<T>`: every value of the key, in order.
    Repeated,
    /// Any other `T: Default`: its default without the key.
    Defaulted,
}

/// What a variant's attribute makes it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `#[route("/pattern")]`: a location of its own.
    Route,
    /// `#[nest("/prefix")]`: a prefix over a child route type.
    Nest,
}

/// Expand `#[derive(Routable)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let routes = Refusals::collect(|refusals| routes(input, refusals))?;
    let (nests, own): (Vec<&Route<'_>>, Vec<&Route<'_>>) =
        routes.iter().partition(|route| route.child.is_some());
    let mut exact_entries: Vec<(&Route<'_>, &[Segment])> = Vec::new();
    let mut catch_all_entries: Vec<(&Route<'_>, &[Segment])> = Vec::new();
    for route in &own {
        if pattern::is_catch_all(&route.segments) {
            catch_all_entries.push((route, route.segments.as_slice()));
        } else {
            exact_entries.push((route, route.segments.as_slice()));
        }
        for (_, redir_segs) in &route.redirects {
            if pattern::is_catch_all(redir_segs) {
                catch_all_entries.push((route, redir_segs.as_slice()));
            } else {
                exact_entries.push((route, redir_segs.as_slice()));
            }
        }
    }
    let exact_patterns: Vec<&[Segment]> = exact_entries.iter().map(|(_, s)| *s).collect();
    let catch_all_patterns: Vec<&[Segment]> = catch_all_entries.iter().map(|(_, s)| *s).collect();
    let prefixes: Vec<&[Segment]> = nests.iter().map(|r| r.segments.as_slice()).collect();

    let widgets = crate::runtime_path::Runtime::Widgets.resolve(input.ident.span())?;
    let name = &input.ident;
    let to_path_arms = routes
        .iter()
        .map(|route| to_path_arm(name, route, &widgets));
    let own_candidates: Vec<TokenStream> = pattern::match_order(&exact_patterns)
        .into_iter()
        .map(|index| {
            let (route, segs) = exact_entries[index];
            candidate_for(route, segs)
        })
        .collect();
    let nest_candidates: Vec<TokenStream> = pattern::nest_order(&prefixes)
        .into_iter()
        .map(|index| nest_candidate(name, nests[index]))
        .collect();
    let catch_all_candidates: Vec<TokenStream> = pattern::match_order(&catch_all_patterns)
        .into_iter()
        .map(|index| {
            let (route, segs) = catch_all_entries[index];
            catch_all_candidate_for(route, segs)
        })
        .collect();
    let assertions = routes.iter().flat_map(|route| assertions(route, &widgets));
    // The most fixed segments a candidate looks at.
    let longest = exact_entries
        .iter()
        .map(|(_, s)| s.len())
        .chain(
            catch_all_entries
                .iter()
                .map(|(_, s)| pattern::fixed_prefix(s).len()),
        )
        .chain(nests.iter().map(|r| r.segments.len()))
        .max()
        .unwrap_or(0);

    // The parameters and the locals of the generated parse.
    let path = local("path");
    let failure = local("failure");
    let read = local("read");
    let exact = local("exact");
    let head = local("head");
    let matcher = local("matcher");
    // Each local is bound only where a candidate reads it, so that the
    // expansion of every shape of route type compiles without a warning.
    let reads_head = nests.iter().any(|route| !route.segments.is_empty())
        || catch_all_entries
            .iter()
            .any(|(_, s)| !pattern::fixed_prefix(s).is_empty());
    let segments = (!own_candidates.is_empty() || reads_head).then(|| {
        quote! {
            let #read = #widgets::__derive::Segments::<#longest>::new(#path);
        }
    });
    let own_block = (!own_candidates.is_empty()).then(|| {
        quote! {
            if let ::core::option::Option::Some(#exact) = #read.exact() {
                #(#own_candidates)*
            }
        }
    });
    let head_binding = reads_head.then(|| quote!(let #head = #read.head();));
    let is_root_route = is_root_route(name, &routes, &widgets);
    let is_catch_all = is_catch_all(name, &routes, &widgets);
    let same_page = same_page(name, &routes, &widgets);
    let back_stack_canonical = back_stack_canonical(name, &routes, &widgets);
    let result_type = result_type(name, &routes, &widgets);
    let nest::NestExpansion { nest_site, impls } = nest::generate(name, &routes, &widgets);
    Ok(quote! {
        const _: () = {
            #[automatically_derived]
            impl #widgets::Routable for #name {
                fn to_path(&self) -> #widgets::__derive::RoutePath {
                    match self {
                        #(#to_path_arms)*
                    }
                }

                fn from_path(
                    #path: &#widgets::__derive::RoutePath,
                ) -> ::core::result::Result<Self, #widgets::__derive::RouteParseError> {
                    <Self as #widgets::Routable>::__from_ref(
                        #widgets::__derive::RoutePathRef::from(#path),
                    )
                    .map_err(|#failure| #failure.into_error(#path))
                }

                fn __from_ref(
                    #path: #widgets::__derive::RoutePathRef<'_>,
                ) -> ::core::result::Result<Self, #widgets::__derive::ParseFailure> {
                    #(#assertions)*
                    #segments
                    let mut #matcher = #widgets::__derive::Matcher::new(#path);
                    #own_block
                    #head_binding
                    #(#nest_candidates)*
                    #(#catch_all_candidates)*
                    ::core::result::Result::Err(#matcher.finish())
                }

                #result_type

                #nest_site

                #is_root_route

                #is_catch_all

                #same_page

                #back_stack_canonical
            }

            #impls
        };
    })
}

/// `fn __back_stack_canonical`: true when this route type or any `#[nest]`
/// descendant declares `#[redirect]`, so alias URLs derive canonical ancestors
/// without printing `to_path` on route trees that have no redirects.
fn back_stack_canonical(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> TokenStream {
    if routes.iter().any(|r| !r.redirects.is_empty()) {
        return quote! {
            fn __back_stack_canonical() -> bool {
                true
            }
        };
    }
    let child_checks: Vec<TokenStream> = routes
        .iter()
        .filter(|r| r.child.is_some())
        .map(|route| {
            let marker = nest::marker(name, route);
            quote!(#widgets::__derive::child_back_stack_canonical::<Self, #marker>())
        })
        .collect();
    if child_checks.is_empty() {
        return TokenStream::new();
    }
    quote! {
        fn __back_stack_canonical() -> bool {
            #(#child_checks)||*
        }
    }
}

/// `fn __is_root_route`: whether a variant carries `root` or delegates to its
/// nested child.
fn is_root_route(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> TokenStream {
    if !routes.iter().any(|r| r.is_root || r.child.is_some()) {
        return TokenStream::new();
    }
    let child = local("child");
    let arms = routes.iter().map(|route| {
        let variant = &route.variant.ident;
        if let Some(Child { member, .. }) = &route.child {
            let marker = nest::marker(name, route);
            let pat = match member {
                Member::Unnamed(_) => quote!(Self::#variant(#child)),
                Member::Named(_) => quote!(Self::#variant { #member: #child, .. }),
            };
            quote! {
                #pat => #widgets::__derive::child_is_root::<Self, #marker>(
                    ::core::ops::Deref::deref(#child),
                ),
            }
        } else if route.is_root {
            let pat = if route.named {
                quote!(Self::#variant { .. })
            } else {
                quote!(Self::#variant)
            };
            quote!(#pat => true,)
        } else {
            let pat = if route.named {
                quote!(Self::#variant { .. })
            } else {
                quote!(Self::#variant)
            };
            quote!(#pat => false,)
        }
    });
    quote! {
        fn __is_root_route(&self) -> bool {
            match self {
                #(#arms)*
            }
        }
    }
}

/// `fn __is_catch_all`: whether a variant is a trailing `:..name` catch-all
/// or delegates to its nested child, so `back_stack` does not synthesize
/// catch-all pages as intermediate ancestors.
fn is_catch_all(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> TokenStream {
    if !routes
        .iter()
        .any(|r| pattern::is_catch_all(&r.segments) || r.child.is_some())
    {
        return TokenStream::new();
    }
    let child = local("child");
    let arms = routes.iter().map(|route| {
        let variant = &route.variant.ident;
        if let Some(Child { member, .. }) = &route.child {
            let marker = nest::marker(name, route);
            let pat = match member {
                Member::Unnamed(_) => quote!(Self::#variant(#child)),
                Member::Named(_) => quote!(Self::#variant { #member: #child, .. }),
            };
            quote! {
                #pat => #widgets::__derive::child_is_catch_all::<Self, #marker>(
                    ::core::ops::Deref::deref(#child),
                ),
            }
        } else if pattern::is_catch_all(&route.segments) {
            let pat = if route.named {
                quote!(Self::#variant { .. })
            } else {
                quote!(Self::#variant)
            };
            quote!(#pat => true,)
        } else {
            let pat = if route.named {
                quote!(Self::#variant { .. })
            } else {
                quote!(Self::#variant)
            };
            quote!(#pat => false,)
        }
    });
    quote! {
        fn __is_catch_all(&self) -> bool {
            match self {
                #(#arms)*
            }
        }
    }
}

/// `fn __same_page`: compares variant and path parameters while ignoring
/// `#[query]` fields, recursing into `#[nest]` children.
fn same_page(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> TokenStream {
    if !routes
        .iter()
        .any(|r| r.child.is_some() || r.fields.iter().any(|f| f.query.is_some()))
    {
        return TokenStream::new();
    }
    let other = local("other");
    let arms: Vec<TokenStream> = routes
        .iter()
        .map(|route| {
            let variant = &route.variant.ident;
            let path_fields: Vec<&RouteField<'_>> =
                route.fields.iter().filter(|f| f.query.is_none()).collect();
            let has_query = route.fields.iter().any(|f| f.query.is_some());
            let lhs_bindings: Vec<TokenStream> = path_fields
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let field_ident = f.ident;
                    let bind = local(&format!("lhs_{i}"));
                    quote!(#field_ident: #bind)
                })
                .collect();
            let rhs_bindings: Vec<TokenStream> = path_fields
                .iter()
                .enumerate()
                .map(|(i, f)| {
                    let field_ident = f.ident;
                    let bind = local(&format!("rhs_{i}"));
                    quote!(#field_ident: #bind)
                })
                .collect();
            let mut checks: Vec<TokenStream> = (0..path_fields.len())
                .map(|i| {
                    let lhs = local(&format!("lhs_{i}"));
                    let rhs = local(&format!("rhs_{i}"));
                    quote!(#lhs == #rhs)
                })
                .collect();
            if let Some(Child { member, .. }) = &route.child {
                let marker = nest::marker(name, route);
                let lhs_child = local("lhs_child");
                let rhs_child = local("rhs_child");
                checks.push(quote!(
                    #widgets::__derive::child_same_page::<Self, #marker>(
                        ::core::ops::Deref::deref(#lhs_child),
                        ::core::ops::Deref::deref(#rhs_child),
                    )
                ));
                let (lhs_pat, rhs_pat) = match member {
                    Member::Unnamed(_) => (
                        quote!(Self::#variant(#lhs_child)),
                        quote!(Self::#variant(#rhs_child)),
                    ),
                    Member::Named(_) => (
                        quote!(Self::#variant { #(#lhs_bindings,)* #member: #lhs_child }),
                        quote!(Self::#variant { #(#rhs_bindings,)* #member: #rhs_child }),
                    ),
                };
                quote!((#lhs_pat, #rhs_pat) => #(#checks)&&*,)
            } else {
                let dots = has_query.then(|| quote!(..));
                let (lhs_pat, rhs_pat) = if route.named {
                    (
                        quote!(Self::#variant { #(#lhs_bindings,)* #dots }),
                        quote!(Self::#variant { #(#rhs_bindings,)* #dots }),
                    )
                } else {
                    (quote!(Self::#variant), quote!(Self::#variant))
                };
                if checks.is_empty() {
                    quote!((#lhs_pat, #rhs_pat) => true,)
                } else {
                    quote!((#lhs_pat, #rhs_pat) => #(#checks)&&*,)
                }
            }
        })
        .collect();
    let fallback = (routes.len() > 1).then(|| quote!(_ => false,));
    quote! {
        fn __same_page(&self, #other: &Self) -> bool {
            match (self, #other) {
                #(#arms)*
                #fallback
            }
        }
    }
}

/// `fn result_type`: what each `#[route]` variant declares with `returns`, and
/// what the child of a `#[nest]` variant answers. Nothing when every variant
/// returns `()`, which is the trait's default.
fn result_type(name: &Ident, routes: &[Route<'_>], widgets: &Path) -> TokenStream {
    let child = local("child");
    let arms: Vec<TokenStream> = routes
        .iter()
        .filter_map(|route| {
            let variant = &route.variant.ident;
            if let Some(ty) = &route.returns {
                let declared = quote_spanned! {ty.span()=>
                    #widgets::ResultType::of::<#ty>()
                };
                return Some(quote!(Self::#variant { .. } => #declared,));
            }
            let Child { member, .. } = route.child.as_ref()?;
            let marker = nest::marker(name, route);
            Some(quote! {
                Self::#variant { #member: #child, .. } => #widgets::__derive::child_result_type::<Self, #marker>(
                    ::core::ops::Deref::deref(#child),
                ),
            })
        })
        .collect();
    if arms.is_empty() {
        return TokenStream::new();
    }
    // A fallback no value reaches is a warning.
    let others =
        (arms.len() < routes.len()).then(|| quote!(_ => #widgets::ResultType::of::<()>(),));
    quote! {
        fn result_type(&self) -> #widgets::ResultType {
            match self {
                #(#arms)*
                #others
            }
        }
    }
}

/// The checks the generated parse runs at compile time, each spanned at the
/// type it checks so that a missing bound is reported on the field.
///
/// A `Nested<C>` field needs no check here: `C: Routable` is the bound of
/// `Nest::Child`, which the variant's `Nest` impl reports on the field, and
/// every other use of `C` reaches it through that impl.
fn assertions(route: &Route<'_>, widgets: &Path) -> Vec<TokenStream> {
    route
        .fields
        .iter()
        .map(|field| match (&field.query, field.catch_all_item) {
            (None, Some(item_ty)) => quote_spanned! {item_ty.span()=>
                #widgets::__derive::assert_segment::<#item_ty>();
            },
            (None, None) => {
                let ty = field.ty;
                quote_spanned! {ty.span()=>
                    #widgets::__derive::assert_segment::<#ty>();
                }
            }
            (
                Some(QueryField {
                    kind: QueryKind::Defaulted,
                    value,
                    ..
                }),
                _,
            ) => quote_spanned! {value.span()=>
                #widgets::__derive::assert_query_defaulted::<#value>();
            },
            (Some(QueryField { value, .. }), _) => quote_spanned! {value.span()=>
                #widgets::__derive::assert_segment::<#value>();
            },
        })
        .collect()
}

/// Read the type's variants and their routes.
///
/// Every refusal the derive makes of its input is made here, before the
/// runtime path is looked up, and all of them are recorded: one build shows
/// the author each thing to change.
fn routes<'a>(input: &'a DeriveInput, refusals: &mut Refusals) -> syn::Result<Vec<Route<'a>>> {
    if let Some(generic) = generics::declared(&input.generics) {
        refusals.push(syn::Error::new_spanned(
            generic,
            "derive(Routable) takes no generics: a route type is concrete",
        ));
    }
    refuse_misplaced(
        &input.attrs,
        "route",
        "`#[route]` gives a variant its path pattern; the type takes none",
        refusals,
    );
    refuse_misplaced(
        &input.attrs,
        "nest",
        "`#[nest]` gives a variant the prefix of its child route; the type takes none",
        refusals,
    );
    refuse_misplaced(
        &input.attrs,
        "query",
        "`#[query]` marks a field of a variant; the type takes none",
        refusals,
    );
    refuse_misplaced(
        &input.attrs,
        "redirect",
        "`#[redirect]` gives a `#[route]` variant an alias path; the type takes none",
        refusals,
    );
    refuse_unread(input, &["route", "query", "nest", "redirect"], refusals);
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "derive(Routable) supports enums: one variant per location",
        ));
    };
    if data.variants.is_empty() {
        refusals.push(syn::Error::new(
            input.ident.span(),
            "derive(Routable) needs at least one variant",
        ));
    }

    let mut routes: Vec<Route<'a>> = Vec::with_capacity(data.variants.len());
    for variant in &data.variants {
        refuse_misplaced(
            &variant.attrs,
            "query",
            "`#[query]` marks a field; the variant takes `#[route(\"/path\")]`",
            refusals,
        );
        for field in &variant.fields {
            refuse_misplaced(
                &field.attrs,
                "route",
                "`#[route]` gives a variant its path pattern; it does not go on a field",
                refusals,
            );
            refuse_misplaced(
                &field.attrs,
                "nest",
                "`#[nest]` gives a variant the prefix of its child route; it does not go on a \
                 field: the child's field is the `Nested<_>` one",
                refusals,
            );
            refuse_misplaced(
                &field.attrs,
                "redirect",
                "`#[redirect]` gives a `#[route]` variant an alias path; it does not go on a field",
                refusals,
            );
        }
        let Some(route) = route(variant, refusals) else {
            continue;
        };
        // Check primary pattern and every `#[redirect]` pattern against all earlier patterns.
        let check_conflict = |lit: &LitStr, segs: &[Segment], refusals: &mut Refusals| {
            for earlier in &routes {
                if earlier.kind != route.kind {
                    continue;
                }
                if pattern::same_shape(&earlier.segments, segs) {
                    let message = if route.kind == Kind::Nest {
                        format!(
                            "the prefix `{}` has the same shape as the prefix of `{}`, `{}`: every \
                             location below it would be handed to the child of whichever is tried \
                             first; tell them apart by a literal segment",
                            lit.value(),
                            earlier.variant.ident,
                            earlier.literal.value(),
                        )
                    } else {
                        format!(
                            "`{}` has the same shape as the pattern of `{}`, `{}`: `{}` could never be \
                             parsed",
                            lit.value(),
                            earlier.variant.ident,
                            earlier.literal.value(),
                            route.variant.ident,
                        )
                    };
                    refusals.push(syn::Error::new(lit.span(), message));
                    return;
                }
                for (e_lit, e_segs) in &earlier.redirects {
                    if pattern::same_shape(e_segs, segs) {
                        refusals.push(syn::Error::new(
                            lit.span(),
                            format!(
                                "`{}` has the same shape as the redirect of `{}`, `{}`",
                                lit.value(),
                                earlier.variant.ident,
                                e_lit.value(),
                            ),
                        ));
                        return;
                    }
                }
            }
        };
        check_conflict(&route.literal, &route.segments, refusals);
        for (idx, (r_lit, r_segs)) in route.redirects.iter().enumerate() {
            if pattern::same_shape(&route.segments, r_segs) {
                refusals.push(syn::Error::new(
                    r_lit.span(),
                    format!(
                        "`#[redirect(\"{}\")]` has the same shape as `#[route(\"{}\")]`",
                        r_lit.value(),
                        route.literal.value(),
                    ),
                ));
            } else if route.redirects[..idx]
                .iter()
                .any(|(_, prev)| pattern::same_shape(prev, r_segs))
            {
                refusals.push(syn::Error::new(
                    r_lit.span(),
                    format!("duplicate `#[redirect]` shape `{}`", r_lit.value()),
                ));
            } else {
                check_conflict(r_lit, r_segs, refusals);
            }
        }
        routes.push(route);
    }
    Ok(routes)
}

/// Whether `variant` is a `#[route]` or a `#[nest]` variant; `None`, with
/// the refusal recorded, for one that carries both.
fn kind(variant: &Variant, refusals: &mut Refusals) -> Option<Kind> {
    let nest = named(&variant.attrs, "nest").next();
    let route = named(&variant.attrs, "route").next();
    match (route, nest) {
        (Some(_), Some(nest)) => {
            refusals.push(syn::Error::new_spanned(
                nest,
                format!(
                    "`{}` takes `#[route(\"/path\")]` or `#[nest(\"/prefix\")]`, not both",
                    variant.ident
                ),
            ));
            None
        }
        (None, Some(_)) => Some(Kind::Nest),
        _ => Some(Kind::Route),
    }
}

/// The refusal of a `#[nest]` variant that does not hold exactly one
/// `Nested<_>` field.
fn nest_without_one_child(variant: &Variant) -> syn::Error {
    syn::Error::new(
        variant.ident.span(),
        format!(
            "the `#[nest]` variant `{}` holds exactly one `Nested<_>` field, the child route: \
             `{}(Nested<ChildRoute>)`, or a named field beside the prefix parameters",
            variant.ident, variant.ident
        ),
    )
}

/// Read one variant's route, recording each refusal of it.
///
/// `None` for a variant whose pattern cannot be read. A route returned with a
/// refusal recorded is never expanded; it is there for the shape of its
/// pattern, which the variants after it are compared with.
fn route<'a>(variant: &'a Variant, refusals: &mut Refusals) -> Option<Route<'a>> {
    let kind = kind(variant, refusals)?;
    if kind == Kind::Nest {
        refuse_misplaced(
            &variant.attrs,
            "redirect",
            "`#[redirect]` applies only to `#[route]` variants, not `#[nest]` variants",
            refusals,
        );
        // Every field, the child's and a tuple variant's included.
        for field in &variant.fields {
            refuse_misplaced(
                &field.attrs,
                "query",
                "a `#[nest]` variant reads no query: the query is its child's, and the \
                 innermost route reads it",
                refusals,
            );
        }
    }
    // The named fields other than the child; `None` for a tuple variant,
    // whose fields no parameter could name.
    let mut child: Option<Child<'a>> = None;
    let fields: Option<Vec<RouteField<'a>>> = match &variant.fields {
        Fields::Unit => {
            if kind == Kind::Nest {
                refusals.push(nest_without_one_child(variant));
            }
            Some(Vec::new())
        }
        Fields::Named(named) => {
            let mut fields = Vec::new();
            let mut children = 0_usize;
            for field in &named.named {
                let ident = field
                    .ident
                    .as_ref()
                    .expect("BUG: a named field has an ident");
                let name = ident.unraw().to_string();
                if let Some(inner) = single_argument(&field.ty, "Nested") {
                    match kind {
                        Kind::Route => refusals.push(syn::Error::new_spanned(
                            &field.ty,
                            format!(
                                "`Nested<_>` holds the child route of a `#[nest(\"/prefix\")]` \
                                 variant; `{}` is a `#[route]` variant",
                                variant.ident
                            ),
                        )),
                        Kind::Nest => {
                            children += 1;
                            child = Some(Child {
                                member: Member::Named(ident.clone()),
                                ty: inner,
                            });
                        }
                    }
                    continue;
                }
                let query = match kind {
                    Kind::Route => query_attribute(field, &name, refusals),
                    Kind::Nest => {
                        // `#[query]` on any field of the variant was refused
                        // above; such a field still counts as a query field,
                        // so it is not reported again as missing from the
                        // prefix.
                        super::attribute::named(&field.attrs, "query")
                            .next()
                            .map(|_| QueryField {
                                key: name.clone(),
                                key_stated: false,
                                kind: QueryKind::Defaulted,
                                value: &field.ty,
                            })
                    }
                };
                fields.push(RouteField {
                    ident,
                    ty: &field.ty,
                    query,
                    name,
                    catch_all_item: None,
                });
            }
            if kind == Kind::Nest && children != 1 {
                refusals.push(nest_without_one_child(variant));
                child = None;
            }
            Some(fields)
        }
        Fields::Unnamed(unnamed) => {
            match kind {
                Kind::Route => refusals.push(syn::Error::new(
                    variant.ident.span(),
                    format!(
                        "derive(Routable) takes unit and named-field variants; name the fields \
                         of `{}`. A tuple variant holds a child route: \
                         `#[nest(\"/prefix\")] {}(Nested<ChildRoute>)`",
                        variant.ident, variant.ident
                    ),
                )),
                Kind::Nest => {
                    let children: Vec<&Type> = unnamed
                        .unnamed
                        .iter()
                        .filter_map(|field| single_argument(&field.ty, "Nested"))
                        .collect();
                    match (children.as_slice(), unnamed.unnamed.len()) {
                        ([inner], 1) => {
                            child = Some(Child {
                                member: Member::from(0),
                                ty: inner,
                            });
                        }
                        ([_], _) => refusals.push(syn::Error::new(
                            variant.ident.span(),
                            format!(
                                "a tuple `#[nest]` variant holds its `Nested<_>` field alone; \
                                 name the fields of `{}` to fill its prefix parameters",
                                variant.ident
                            ),
                        )),
                        _ => refusals.push(nest_without_one_child(variant)),
                    }
                }
            }
            None
        }
    };
    // A tuple `#[nest]` variant has no field a prefix parameter could name;
    // its parameters are checked against that empty list.
    let tuple_nest = kind == Kind::Nest && matches!(variant.fields, Fields::Unnamed(_));
    let mut fields = if tuple_nest { Some(Vec::new()) } else { fields };

    let (literal, is_root, returns, branches) = match kind {
        Kind::Route => {
            let (literal, is_root, returns) = route_attribute(variant, refusals)?;
            (literal, is_root, returns, false)
        }
        Kind::Nest => {
            let (literal, branches) = nest_attribute(variant, refusals)?;
            (literal, false, None, branches)
        }
    };
    let segments = refusals.value(
        match kind {
            Kind::Route => pattern::parse(&literal.value()),
            Kind::Nest => pattern::parse_prefix(&literal.value()),
        }
        .map_err(|reason| syn::Error::new(literal.span(), reason)),
    )?;
    let what = match kind {
        Kind::Route => "pattern",
        Kind::Nest => "prefix",
    };

    let redirects = if kind == Kind::Route {
        redirect_attributes(variant, refusals)
    } else {
        Vec::new()
    };

    if let Some(fields) = &mut fields {
        validate_pattern_fields(
            &literal, &segments, what, variant, fields, tuple_nest, kind, true, refusals,
        );
        for (redir_lit, redir_segs) in &redirects {
            validate_pattern_fields(
                redir_lit,
                redir_segs,
                "redirect pattern",
                variant,
                fields,
                tuple_nest,
                kind,
                false,
                refusals,
            );
        }
        let mut keys: Vec<(&str, &Ident)> = Vec::new();
        for field in fields.iter() {
            let Some(query) = field.query.as_ref().filter(|query| query.key_stated) else {
                continue;
            };
            match keys.iter().find(|(key, _)| *key == query.key) {
                Some((key, earlier)) => refusals.push(syn::Error::new(
                    field.ident.span(),
                    format!(
                        "field `{}` reads the query key `{key}`, which field `{}` already reads; \
                         give one of them another key with `#[query(rename = \"...\")]`",
                        field.name,
                        earlier.unraw(),
                    ),
                )),
                None => keys.push((&query.key, field.ident)),
            }
        }
    }

    // A `#[nest]` variant whose child was refused is still returned, for the
    // shape of its prefix; it is never expanded.
    Some(Route {
        variant,
        literal,
        is_root,
        returns,
        redirects,
        branches,
        segments,
        named: matches!(variant.fields, Fields::Named(_)),
        fields: fields.unwrap_or_default(),
        kind,
        child,
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared validation helper for both primary `#[route]`/`#[nest]` and `#[redirect]` patterns"
)]
fn validate_pattern_fields<'a>(
    literal: &LitStr,
    segments: &[Segment],
    what: &str,
    variant: &'a Variant,
    fields: &mut [RouteField<'a>],
    tuple_nest: bool,
    kind: Kind,
    record_catch_all: bool,
    refusals: &mut Refusals,
) {
    let mut seen: Vec<&str> = Vec::new();
    for segment in segments {
        let (param, is_catch_all) = match segment {
            Segment::Literal(_) => continue,
            Segment::Param(p) => (p, false),
            Segment::CatchAll(p) => (p, true),
        };
        if seen.contains(&param.as_str()) {
            refusals.push(syn::Error::new(
                literal.span(),
                format!("`:{param}` appears twice in the {what}"),
            ));
            continue;
        }
        seen.push(param);
        match fields.iter_mut().find(|field| field.name == *param) {
            None if tuple_nest => refusals.push(syn::Error::new(
                literal.span(),
                format!(
                    "`:{param}` names no field of `{}`: a tuple `#[nest]` variant holds its \
                     `Nested<_>` field alone; name the fields to fill the prefix parameters: \
                     `{} {{ {param}: …, route: Nested<ChildRoute> }}`",
                    variant.ident, variant.ident
                ),
            )),
            None => refusals.push(syn::Error::new(
                literal.span(),
                format!("`:{param}` names no field of `{}`", variant.ident),
            )),
            Some(field) if field.query.is_some() => refusals.push(syn::Error::new(
                field.ident.span(),
                format!(
                    "field `{param}` is both a path parameter and `#[query]`: drop `:{param}` \
                     from the {what} or the `#[query]` attribute"
                ),
            )),
            Some(field) if is_catch_all => {
                if !record_catch_all && field.catch_all_item.is_none() {
                    refusals.push(syn::Error::new(
                        literal.span(),
                        format!(
                            "redirect catch-all `:..{param}` requires `#[route]` to bind \
                             `{param}` as catch-all `:..{param}` too"
                        ),
                    ));
                } else if let Some(inner) = single_argument(field.ty, "Vec") {
                    if record_catch_all {
                        field.catch_all_item = Some(inner);
                    }
                } else {
                    let ty = field.ty;
                    refusals.push(syn::Error::new_spanned(
                        ty,
                        format!(
                            "catch-all `:..{param}` requires a `Vec<_>` field, found `{}`",
                            quote!(#ty)
                        ),
                    ));
                }
            }
            Some(field) if !record_catch_all && field.catch_all_item.is_some() => {
                refusals.push(syn::Error::new(
                    literal.span(),
                    format!(
                        "redirect parameter `:{param}` must be catch-all `:..{param}` to match \
                         `#[route]`"
                    ),
                ));
            }
            Some(_) => {}
        }
    }
    for field in fields
        .iter()
        .filter(|field| field.query.is_none() && !seen.contains(&field.name.as_str()))
    {
        let hint = match kind {
            Kind::Route => format!(
                "add a `:{}` segment, or mark it `#[query]` to read it from the query",
                field.name
            ),
            Kind::Nest => format!("add a `:{}` segment", field.name),
        };
        refusals.push(syn::Error::new(
            field.ident.span(),
            format!(
                "field `{}` is not in the {what} `{}`: {hint}",
                field.name,
                literal.value(),
            ),
        ));
    }
}

/// Read all `#[redirect("/old")]` attributes on a `#[route]` variant.
fn redirect_attributes(variant: &Variant, refusals: &mut Refusals) -> Vec<(LitStr, Vec<Segment>)> {
    let mut out = Vec::new();
    for attribute in named(&variant.attrs, "redirect") {
        let usage = || {
            syn::Error::new_spanned(
                attribute,
                "`#[redirect]` takes one string literal, the alias path pattern: `#[redirect(\"/old/:id\")]`",
            )
        };
        let parsed = match attribute.meta.require_list() {
            Ok(list) if !list.tokens.is_empty() => syn::parse2::<LitStr>(list.tokens.clone()),
            _ => Err(usage()),
        };
        let Some(lit) = refusals.value(parsed) else {
            continue;
        };
        let Some(segs) = refusals.value(
            pattern::parse(&lit.value()).map_err(|reason| syn::Error::new(lit.span(), reason)),
        ) else {
            continue;
        };
        out.push((lit, segs));
    }
    out
}

/// `route` gives a variant its pattern and `query` marks a variant's field.
/// The derive registers both for the whole item, so anywhere else rustc
/// accepts them and the derive would not read them: each one found in
/// `attrs`, a place that takes no `name`, is refused.
fn refuse_misplaced(attrs: &[Attribute], name: &str, message: &str, refusals: &mut Refusals) {
    for attribute in named(attrs, name) {
        refusals.push(syn::Error::new_spanned(attribute, message));
    }
}

/// What a variant's one `#[route("…")]` gives: the pattern, whether `root` is
/// set, and the type its page returns when `returns = T` declares one. `None`,
/// with the refusal recorded, for a variant without one that reads.
fn route_attribute(
    variant: &Variant,
    refusals: &mut Refusals,
) -> Option<(LitStr, bool, Option<Type>)> {
    let mut attributes = named(&variant.attrs, "route");
    let Some(attribute) = attributes.next() else {
        refusals.push(syn::Error::new(
            variant.ident.span(),
            format!(
                "variant `{}` needs a `#[route(\"/path\")]` attribute with its path pattern",
                variant.ident
            ),
        ));
        return None;
    };
    for repeated in attributes {
        refusals.push(syn::Error::new_spanned(
            repeated,
            "a variant takes one `#[route]` attribute",
        ));
    }
    let usage = || {
        syn::Error::new_spanned(
            attribute,
            "`#[route]` takes one string literal, the path pattern: `#[route(\"/note/:id\")]`",
        )
    };
    let parser = |input: syn::parse::ParseStream<'_>| {
        let literal: LitStr = input.parse()?;
        let mut is_root = false;
        let mut returns: Option<Type> = None;
        let only = "`#[route]` takes only the path pattern and optional `root` or `returns = Type`";
        while !input.is_empty() {
            if input.parse::<syn::Token![,]>().is_err() {
                return Err(input.error(only));
            }
            if input.is_empty() {
                break;
            }
            let ident: Ident = input.parse().map_err(|_| input.error(only))?;
            if ident.unraw() == "root" {
                if is_root {
                    return Err(syn::Error::new(ident.span(), "`root` is given twice"));
                }
                is_root = true;
            } else if ident.unraw() == "returns" {
                if returns.is_some() {
                    return Err(syn::Error::new(ident.span(), "`returns` is given twice"));
                }
                input.parse::<syn::Token![=]>()?;
                let ty: Type = input.parse()?;
                returns = Some(ty);
            } else {
                return Err(syn::Error::new(ident.span(), only));
            }
        }
        Ok((literal, is_root, returns))
    };
    let read = match attribute.meta.require_list() {
        Ok(list) if !list.tokens.is_empty() => parser.parse2(list.tokens.clone()),
        _ => Err(usage()),
    };
    refusals.value(read)
}

/// The field's `#[query]` or `#[query(rename = "key")]`, read with the kind
/// its type spells; `None` for a path parameter.
///
/// A field that carries the attribute is a query field even when the
/// attribute is refused, so the refusal is not followed by one that the field
/// is missing from the pattern.
fn query_attribute<'a>(
    field: &'a syn::Field,
    name: &str,
    refusals: &mut Refusals,
) -> Option<QueryField<'a>> {
    let mut attributes = named(&field.attrs, "query");
    let attribute = attributes.next()?;
    let mut key: Option<String> = None;
    let refused = refusals.refused(|refusals| {
        for repeated in attributes {
            refusals.push(syn::Error::new_spanned(
                repeated,
                "a field takes one `#[query]` attribute",
            ));
        }
        if matches!(attribute.meta, syn::Meta::Path(_)) {
            return;
        }
        let mut renamed = false;
        parse_entries(
            attribute,
            "`rename = \"key\"`, or `#[query]` without the parentheses",
            refusals,
            |meta, refusals| {
                if !is_named(&meta.path, "rename") {
                    return Err(meta.error("`#[query]` takes only `rename = \"key\"`"));
                }
                let twice = std::mem::replace(&mut renamed, true);
                let name = meta
                    .value()
                    .and_then(syn::parse::ParseBuffer::parse::<LitStr>);
                // After the value, so that the refusal underlines the whole entry.
                if twice {
                    refusals.push(meta.error("`rename` is given twice"));
                }
                let name = name?;
                if name.value().is_empty() {
                    return Err(syn::Error::new(name.span(), "a query key is not empty"));
                }
                key = Some(name.value());
                Ok(())
            },
        );
    });
    let (kind, value) = match single_argument(&field.ty, "Option") {
        Some(inner) => (QueryKind::Optional, inner),
        None => match single_argument(&field.ty, "Vec") {
            Some(inner) => (QueryKind::Repeated, inner),
            None => (QueryKind::Defaulted, &field.ty),
        },
    };
    Some(QueryField {
        key: key.unwrap_or_else(|| name.to_owned()),
        key_stated: !refused,
        kind,
        value,
    })
}

/// `T` when `ty` is spelled `Name<T>` (with any path before `Name`),
/// unwrapping `Type::Group` and `Type::Paren` so `macro_rules!`-expanded
/// `$ty:ty` fields match.
fn single_argument<'a>(mut ty: &'a Type, name: &str) -> Option<&'a Type> {
    loop {
        match ty {
            Type::Group(group) => ty = &group.elem,
            Type::Paren(paren) => ty = &paren.elem,
            _ => break,
        }
    }
    let Type::Path(path) = ty else {
        return None;
    };
    let last = path.path.segments.last()?;
    if last.ident.unraw() != name {
        return None;
    }
    let syn::PathArguments::AngleBracketed(arguments) = &last.arguments else {
        return None;
    };
    match arguments.args.iter().collect::<Vec<_>>().as_slice() {
        [syn::GenericArgument::Type(inner)] => Some(inner),
        _ => None,
    }
}

/// The prefix of the one `#[nest("…")]` of `variant`, and whether `branches`
/// follows it; `None`, with the
/// refusal recorded, for an attribute that does not read.
fn nest_attribute(variant: &Variant, refusals: &mut Refusals) -> Option<(LitStr, bool)> {
    let mut attributes = named(&variant.attrs, "nest");
    let attribute = attributes
        .next()
        .expect("BUG: a `#[nest]` variant carries the attribute");
    for repeated in attributes {
        refusals.push(syn::Error::new_spanned(
            repeated,
            "a variant takes one `#[nest]` attribute",
        ));
    }
    let usage = || {
        syn::Error::new_spanned(
            attribute,
            "`#[nest]` takes one string literal, the prefix: `#[nest(\"/settings\")]`",
        )
    };
    let parser = |input: syn::parse::ParseStream<'_>| {
        let literal: LitStr = input.parse()?;
        if input.is_empty() {
            return Ok((literal, false));
        }
        input.parse::<syn::Token![,]>()?;
        let entry: Option<syn::Path> = input.fork().parse().ok();
        if entry
            .as_ref()
            .is_some_and(|entry| is_named(entry, "returns"))
        {
            return Err(input.error(
                "a `#[nest]` variant takes no `returns`: it has no page of its own to return a \
                 value from, and only `branches` may follow the prefix",
            ));
        }
        if entry.is_some_and(|entry| is_named(&entry, "branches")) {
            input.parse::<syn::Path>()?;
            if input.is_empty() {
                return Ok((literal, true));
            }
        }
        Err(input.error("only `branches` may follow the prefix of `#[nest]`"))
    };
    let literal = match attribute.meta.require_list() {
        Ok(list) if !list.tokens.is_empty() => parser.parse2(list.tokens.clone()),
        _ => Err(usage()),
    };
    refusals.value(literal)
}

/// `.join("lit").join(field)…`: the segments of the route's pattern or
/// prefix, each parameter read from the binding its field's name makes.
fn joins(route: &Route<'_>) -> Vec<TokenStream> {
    route
        .segments
        .iter()
        .filter_map(|segment| match segment {
            Segment::Literal(text) => Some(quote!(.join(#text))),
            Segment::Param(param) => {
                let field = route
                    .fields
                    .iter()
                    .find(|field| field.name == *param)
                    .expect("BUG: every parameter was checked to name a field");
                let ident = field.ident;
                Some(quote!(.join(#ident)))
            }
            Segment::CatchAll(_) => None,
        })
        .collect()
}

/// `Self::V { a, b }`, binding every field by its name, the child as
/// `child`; `Self::V` for a unit variant.
fn binding(route: &Route<'_>, child: &Ident) -> TokenStream {
    let variant = &route.variant.ident;
    let idents = route.fields.iter().map(|field| field.ident);
    match &route.child {
        Some(Child { member, .. }) => quote!(Self::#variant { #(#idents,)* #member: #child }),
        None if route.named => quote!(Self::#variant { #(#idents),* }),
        None => quote!(Self::#variant),
    }
}

/// The value of a `#[nest]` route: `Self::V(child)` for a tuple variant,
/// `Self::V { inits…, member: child }` for one with named fields. A tuple
/// variant built with `{ 0: … }` would trip clippy's `init_numbered_fields`
/// in the application's crate, where the expansion's spans point.
fn nest_value(route: &Route<'_>, inits: &[TokenStream], child: &TokenStream) -> TokenStream {
    let variant = &route.variant.ident;
    let Child { member, .. } = route
        .child
        .as_ref()
        .expect("BUG: a nest value is built for a `#[nest]` variant");
    match member {
        Member::Unnamed(_) => quote!(Self::#variant(#child)),
        Member::Named(_) => quote!(Self::#variant { #(#inits,)* #member: #child }),
    }
}

/// `Self::V { a, b } => RoutePath::root().join("lit").join(a)…,`; a
/// `#[nest]` variant joins its child's path after its prefix.
fn to_path_arm(name: &Ident, route: &Route<'_>, widgets: &Path) -> TokenStream {
    // The path an arm builds, a query value it reads, and the child it joins.
    let path = local("path");
    let value = local("value");
    let child = local("child");
    let joins = joins(route);
    let pattern = binding(route, &child);
    let queries = route.fields.iter().filter_map(|field| {
        let query = field.query.as_ref()?;
        let ident = field.ident;
        let key = &query.key;
        Some(match query.kind {
            QueryKind::Optional => quote! {
                let #path = match #ident {
                    ::core::option::Option::Some(#value) => #path.with_query(#key, #value),
                    ::core::option::Option::None => #path,
                };
            },
            QueryKind::Repeated => quote! {
                let #path = #ident
                    .iter()
                    .fold(#path, |#path, #value| #path.with_query(#key, #value));
            },
            QueryKind::Defaulted => quote! {
                let #path = #path.with_query(#key, #ident);
            },
        })
    });
    let nested = route.child.as_ref().map(|_| {
        let marker = nest::marker(name, route);
        quote! {
            let #path = #path.join_path(
                &#widgets::__derive::child_path::<Self, #marker>(::core::ops::Deref::deref(#child)),
            );
        }
    });
    let catch_all_join = route.segments.last().and_then(|seg| match seg {
        Segment::CatchAll(param) => {
            let field = route
                .fields
                .iter()
                .find(|f| f.name == *param)
                .expect("BUG: catch-all parameter names a field");
            let ident = field.ident;
            Some(quote! {
                let #path = #ident
                    .iter()
                    .fold(#path, |#path, #value| #path.join(#value));
            })
        }
        _ => None,
    });
    quote! {
        #pattern => {
            let #path = #widgets::__derive::RoutePath::root() #(#joins)*;
            #catch_all_join
            #(#queries)*
            #nested
            #path
        }
    }
}

/// `if let [s_0, s_1, ..] = scrutinee { if s_0.decodes_to("lit") { body } }`:
/// the slice pattern of a pattern or prefix, every segment bound, and each
/// literal compared with the segment as the location spells it, so that an
/// escaped segment is matched without a decoded copy. `rest` adds the `..`
/// of a prefix, which matches the start of the location.
fn matched_segments(
    segments: &[Segment],
    scrutinee: &Ident,
    rest: bool,
    body: &TokenStream,
) -> TokenStream {
    let bindings = (0..segments.len()).map(segment_binding);
    let rest = rest.then(|| quote!(..));
    let literals: Vec<TokenStream> = segments
        .iter()
        .enumerate()
        .filter_map(|(index, segment)| match segment {
            Segment::Literal(text) => {
                let binding = segment_binding(index);
                Some(quote!(#binding.decodes_to(#text)))
            }
            Segment::Param(_) | Segment::CatchAll(_) => None,
        })
        .collect();
    let body = if literals.is_empty() {
        body.clone()
    } else {
        quote! {
            if #(#literals)&&* {
                #body
            }
        }
    };
    quote! {
        if let [#(#bindings,)* #rest] = #scrutinee {
            #body
        }
    }
}

fn matched(route: &Route<'_>, scrutinee: &Ident, rest: bool, body: &TokenStream) -> TokenStream {
    matched_segments(&route.segments, scrutinee, rest, body)
}

fn segment_binding(index: usize) -> Ident {
    local(&format!("segment_{index}"))
}

fn value_of(field: &RouteField<'_>) -> Ident {
    local(&format!("field_{}", field.name))
}

/// `let Some(field_x) = matcher.segment::<T>("x", *segment_i) else { break };`
/// for a path parameter, `catch_all` for a `:..name` catch-all, and the query
/// read for a `#[query]` field.
fn field_parse_for(segments: &[Segment], field: &RouteField<'_>) -> TokenStream {
    let matcher = local("matcher");
    let candidate = label("candidate");
    let value = value_of(field);
    let name = &field.name;
    if let Some(query) = &field.query {
        let ty = query.value;
        let key = &query.key;
        let read = match query.kind {
            QueryKind::Optional => quote!(query_optional),
            QueryKind::Repeated => quote!(query_repeated),
            QueryKind::Defaulted => quote!(query_defaulted),
        };
        return quote! {
            let ::core::option::Option::Some(#value) =
                #matcher.#read::<#ty>(#name, #key)
            else {
                break #candidate;
            };
        };
    }
    if let Some(index) = segments
        .iter()
        .position(|segment| matches!(segment, Segment::CatchAll(p) if *p == field.name))
    {
        let item_ty = field
            .catch_all_item
            .expect("BUG: catch-all field was validated to be Vec<T>");
        return quote! {
            let ::core::option::Option::Some(#value) =
                #matcher.catch_all::<#item_ty>(#name, #index)
            else {
                break #candidate;
            };
        };
    }
    let index = segments
        .iter()
        .position(|segment| matches!(segment, Segment::Param(p) if *p == field.name))
        .expect("BUG: every field was checked to be a parameter");
    let segment = segment_binding(index);
    let ty = field.ty;
    quote! {
        let ::core::option::Option::Some(#value) =
            #matcher.segment::<#ty>(#name, *#segment)
        else {
            break #candidate;
        };
    }
}

fn field_parse(route: &Route<'_>, field: &RouteField<'_>) -> TokenStream {
    field_parse_for(&route.segments, field)
}

/// One exact `#[route]` or `#[redirect]` candidate of the parse.
fn candidate_for(route: &Route<'_>, segments: &[Segment]) -> TokenStream {
    let exact = local("exact");
    let candidate = label("candidate");
    let variant = &route.variant.ident;
    let parses = route
        .fields
        .iter()
        .map(|field| field_parse_for(segments, field));
    let value = if route.named {
        let inits = route.fields.iter().map(|field| {
            let ident = field.ident;
            let value = value_of(field);
            quote!(#ident: #value)
        });
        quote!(Self::#variant { #(#inits),* })
    } else {
        quote!(Self::#variant)
    };
    let body = if route.fields.is_empty() {
        quote!(return ::core::result::Result::Ok(#value);)
    } else {
        quote! {
            #candidate: {
                #(#parses)*
                return ::core::result::Result::Ok(#value);
            }
        }
    };
    matched_segments(segments, &exact, false, &body)
}

/// One catch-all (`/:..name`) `#[route]` or `#[redirect]` candidate, tried
/// after exact routes and `#[nest]` prefixes.
fn catch_all_candidate_for(route: &Route<'_>, segments: &[Segment]) -> TokenStream {
    let head = local("head");
    let candidate = label("candidate");
    let variant = &route.variant.ident;
    let prefix = pattern::fixed_prefix(segments);
    let parses = route
        .fields
        .iter()
        .map(|field| field_parse_for(segments, field));
    let inits = route.fields.iter().map(|field| {
        let ident = field.ident;
        let value = value_of(field);
        quote!(#ident: #value)
    });
    let value = quote!(Self::#variant { #(#inits),* });
    let body = quote! {
        #candidate: {
            #(#parses)*
            return ::core::result::Result::Ok(#value);
        }
    };
    if prefix.is_empty() {
        body
    } else {
        matched_segments(prefix, &head, true, &body)
    }
}

/// One `#[nest]` candidate: a slice pattern over the first segments, its
/// literals compared, the prefix parameters parsed, then the rest of the
/// location handed to the child. A child that matches nothing falls through
/// to the next candidate.
fn nest_candidate(name: &Ident, route: &Route<'_>) -> TokenStream {
    let head = local("head");
    let path = local("path");
    let matcher = local("matcher");
    let child = local("child");
    let candidate = label("candidate");
    let marker = nest::marker(name, route);
    let parses = route.fields.iter().map(|field| field_parse(route, field));
    let inits: Vec<TokenStream> = route
        .fields
        .iter()
        .map(|field| {
            let ident = field.ident;
            let value = value_of(field);
            quote!(#ident: #value)
        })
        .collect();
    let value = nest_value(route, &inits, &quote!(#child));
    let consumed = route.segments.len();
    let body = quote! {
        #candidate: {
            #(#parses)*
            let ::core::option::Option::Some(#child) =
                #matcher.nested::<Self, #marker>(#path.suffix_after(#consumed))
            else {
                break #candidate;
            };
            return ::core::result::Result::Ok(#value);
        }
    };
    if route.segments.is_empty() {
        body
    } else {
        matched(route, &head, true, &body)
    }
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;
    use crate::refusals::assert_refused;

    #[test]
    fn a_route_or_query_attribute_out_of_place_is_refused() {
        let cases: [(&str, DeriveInput, &str); 10] = [
            (
                "route on the type",
                parse_quote! { #[route("/")] enum R { #[route("/")] Home } },
                "`#[route]` gives a variant its path pattern; the type takes none",
            ),
            (
                "query on the type",
                parse_quote! { #[query(rename = "q")] enum R { #[route("/")] Home } },
                "`#[query]` marks a field of a variant; the type takes none",
            ),
            (
                "query on a variant",
                parse_quote! { enum R { #[route("/search")] #[query] Search } },
                "`#[query]` marks a field; the variant takes",
            ),
            (
                "route on a field",
                parse_quote! {
                    enum R { #[route("/note/:id")] Note { #[route("/ignored")] id: u32 } }
                },
                "`#[route]` gives a variant its path pattern; it does not go on a field",
            ),
            (
                "spelled with a raw identifier on the type",
                parse_quote! { #[r#route("/")] enum R { #[route("/")] Home } },
                "`#[route]` gives a variant its path pattern; the type takes none",
            ),
            (
                "an empty query list",
                parse_quote! { enum R { #[route("/search")] Search { #[query()] q: String } } },
                "the list is empty; expected `rename = \"key\"`, or `#[query]` without the \
                 parentheses",
            ),
            (
                "a key renamed twice",
                parse_quote! {
                    enum R {
                        #[route("/search")]
                        Search { #[query(rename = "a", rename = "b")] q: String },
                    }
                },
                "`rename` is given twice",
            ),
            (
                "two fields that read one key",
                parse_quote! {
                    enum R {
                        #[route("/search")]
                        Search { #[query] q: String, #[query(rename = "q")] r#in: String },
                    }
                },
                "field `in` reads the query key `q`, which field `q` already reads",
            ),
            (
                "inside a field's type",
                parse_quote! { enum R { #[route("/")] Home { #[query] f: fn(#[query] u8) } } },
                "`#[query]` does nothing here",
            ),
            (
                "a where clause without a predicate",
                parse_quote! { enum R where { #[route("/")] Home } },
                "derive(Routable) takes no generics",
            ),
        ];
        for (case, input, expected) in cases {
            let Err(refusals) = expand(&input) else {
                panic!("BUG: `{case}` expands");
            };
            let refusals: Vec<String> = refusals
                .into_iter()
                .map(|refusal| refusal.to_string())
                .collect();
            assert!(
                matches!(refusals.as_slice(), [only] if only.contains(expected)),
                "{case}: {refusals:?}"
            );
        }
    }

    #[test]
    fn a_query_field_reads_its_own_name_or_the_one_it_is_renamed_to() {
        let input: DeriveInput = parse_quote! {
            enum R {
                #[r#route("/s")]
                S {
                    #[query]
                    plain: String,
                    #[query(r#rename = "k")]
                    renamed: r#Option<u8>,
                    #[r#query]
                    r#type: Vec<u8>,
                },
            }
        };
        let routes = Refusals::collect(|refusals| routes(&input, refusals))
            .expect("BUG: the route type reads");
        let read: Vec<(&str, QueryKind)> = routes[0]
            .fields
            .iter()
            .map(|field| {
                let query = field
                    .query
                    .as_ref()
                    .expect("BUG: every field carries `#[query]`");
                (query.key.as_str(), query.kind)
            })
            .collect();
        assert!(
            matches!(
                read.as_slice(),
                [
                    ("plain", QueryKind::Defaulted),
                    ("k", QueryKind::Optional),
                    ("type", QueryKind::Repeated),
                ]
            ),
            "{:?}",
            read.iter().map(|(key, _)| key).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_route_attribute_takes_a_pattern_and_returns() {
        let only = "`#[route]` takes only the path pattern and optional `root` or `returns = Type`";
        for (case, input, refusal) in [
            (
                "another entry",
                parse_quote! { enum R { #[route("/", label = "Home")] Home } },
                only,
            ),
            (
                "no comma",
                parse_quote! { enum R { #[route("/" returns = u8)] Home } },
                only,
            ),
            (
                "an entry after the type",
                parse_quote! { enum R { #[route("/", returns = u8, label = "Home")] Home } },
                only,
            ),
            (
                "no type",
                parse_quote! { enum R { #[route("/", returns)] Home } },
                "expected `=`",
            ),
        ] {
            let input: DeriveInput = input;
            let refused = expand(&input).expect_err(case);
            let refused: Vec<String> = refused.into_iter().map(|e| e.to_string()).collect();
            assert!(
                matches!(&refused[..], [only] if only.contains(refusal)),
                "{case}: {refused:?}"
            );
        }
    }

    #[test]
    fn every_refusal_of_a_route_type_is_reported_in_one_build() {
        let input: DeriveInput = parse_quote! {
            #[query]
            enum R<T> where T: Copy {
                #[route("/n/:id")]
                Note(#[route("/x")] u32),
                #[route("nope")]
                #[query]
                Bad,
                #[route("/s")]
                #[route("/again")]
                Search {
                    #[query(nope, rename = "", rename = "z")]
                    a: String,
                    #[query(rename = "x", rename = "y")]
                    b: String,
                    #[query]
                    #[query]
                    c: String,
                    d: u8,
                    e: u8,
                },
                #[route("/a")]
                A,
                #[route("/a")]
                B,
                #[route("/b/:x")]
                C { x: u8 },
                #[route("/b/:y")]
                D { y: u8, #[query(rename = "k")] p: u8, #[query(rename = "k")] q: u8 },
                #[route("/n/:other")]
                Shadow { other: u8 },
                #[route("/e")]
                E {
                    #[query(rename = 2)]
                    q: u8,
                    #[query(rename = "q")]
                    other: u8,
                    #[query(rename = "r", rename = 3)]
                    r: u8,
                    #[query(rename = "r")]
                    s: u8,
                },
                // A field whose `#[query]` is refused anywhere has no key to share,
                // whatever its `rename` says.
                #[route("/f")]
                F {
                    #[query(1, rename = "j")]
                    t: u8,
                    #[query(rename = "t")]
                    u: u8,
                    #[query(rename = "v")]
                    #[query(rename = "w")]
                    v: u8,
                    #[query(rename = "v")]
                    w: u8,
                    #[query(rename = "k" x)]
                    x: u8,
                    #[query(rename = "k")]
                    y: u8,
                    #[query(order = 1)]
                    z: u8,
                    #[query(rename = "z")]
                    zz: u8,
                    #[query(rename = "m", rename = "n")]
                    m: u8,
                    #[query(rename = "n")]
                    n: u8,
                },
            }
        };
        assert_refused(
            expand(&input),
            &[
                "derive(Routable) takes no generics",
                "`#[query]` marks a field of a variant; the type takes none",
                "`#[route]` gives a variant its path pattern; it does not go on a field",
                "name the fields of `Note`",
                "`#[query]` marks a field; the variant takes",
                "a route pattern starts with `/`",
                "`#[query]` takes only `rename = \"key\"`",
                "a query key is not empty",
                "`rename` is given twice",
                "`rename` is given twice",
                "a field takes one `#[query]` attribute",
                "a variant takes one `#[route]` attribute",
                "field `d` is not in the pattern `/s`",
                "field `e` is not in the pattern `/s`",
                "`/a` has the same shape as the pattern of `A`",
                "field `q` reads the query key `k`, which field `p` already reads",
                "`/b/:y` has the same shape as the pattern of `C`",
                "`/n/:other` has the same shape as the pattern of `Note`",
                // A refused `rename` leaves the field's key unknown: no field of `E` is
                // said to share a key.
                "expected string literal",
                "`rename` is given twice",
                "expected string literal",
                // Nor of `F`.
                "expected ident",
                "a field takes one `#[query]` attribute",
                "expected `,`",
                "`#[query]` takes only `rename = \"key\"`",
                "`rename` is given twice",
            ],
        );

        // A type the derive cannot read on from still reports what came before.
        let empty: DeriveInput = parse_quote! { #[query] enum R {} };
        assert_refused(
            expand(&empty),
            &[
                "the type takes none",
                "derive(Routable) needs at least one variant",
            ],
        );
        let not_an_enum: DeriveInput = parse_quote! { #[route("/")] struct S<T>(T); };
        assert_refused(
            expand(&not_an_enum),
            &[
                "derive(Routable) takes no generics",
                "the type takes none",
                "derive(Routable) supports enums",
            ],
        );
    }

    #[test]
    fn every_refusal_of_a_nest_variant_is_reported_once() {
        let cases: [(&str, DeriveInput, &[&str]); 20] = [
            (
                "nest on the type",
                parse_quote! { #[nest("/a")] enum R { #[route("/")] Home } },
                &["`#[nest]` gives a variant the prefix of its child route; the type takes none"],
            ),
            (
                "nest on a field",
                parse_quote! {
                    enum R { #[nest("/a")] A { #[nest("/b")] route: Nested<C> } }
                },
                &["it does not go on a field: the child's field is the `Nested<_>` one"],
            ),
            (
                "route and nest on one variant",
                parse_quote! { enum R { #[route("/a")] #[nest("/a")] A(Nested<C>) } },
                &["`A` takes `#[route(\"/path\")]` or `#[nest(\"/prefix\")]`, not both"],
            ),
            (
                "a unit nest variant",
                parse_quote! { enum R { #[nest("/a")] A } },
                &["the `#[nest]` variant `A` holds exactly one `Nested<_>` field"],
            ),
            (
                "two named children",
                parse_quote! { enum R { #[nest("/a")] A { b: Nested<C>, c: Nested<C> } } },
                &["the `#[nest]` variant `A` holds exactly one `Nested<_>` field"],
            ),
            (
                "a tuple child beside another field",
                parse_quote! { enum R { #[nest("/a")] A(Nested<C>, u8) } },
                &["a tuple `#[nest]` variant holds its `Nested<_>` field alone"],
            ),
            (
                "a tuple route variant",
                parse_quote! { enum R { #[route("/a/:id")] A(u8) } },
                &[
                    "A tuple variant holds a child route: `#[nest(\"/prefix\")] A(Nested<ChildRoute>)`",
                ],
            ),
            (
                "a child in a route variant",
                parse_quote! { enum R { #[route("/a")] A { route: Nested<C> } } },
                &[
                    "`Nested<_>` holds the child route of a `#[nest(\"/prefix\")]` variant; `A` is a \
                   `#[route]` variant",
                ],
            ),
            (
                "a query field, reported once",
                parse_quote! {
                    enum R { #[nest("/a")] A { route: Nested<C>, #[query] tab: Option<String> } }
                },
                &["a `#[nest]` variant reads no query"],
            ),
            (
                "query on the named child",
                parse_quote! { enum R { #[nest("/a")] A { #[query] route: Nested<C> } } },
                &["a `#[nest]` variant reads no query"],
            ),
            (
                "query on the tuple child",
                parse_quote! { enum R { #[nest("/a")] A(#[query] Nested<C>) } },
                &["a `#[nest]` variant reads no query"],
            ),
            (
                "query on a tuple field beside the child",
                parse_quote! { enum R { #[nest("/a")] A(Nested<C>, #[query] u8) } },
                &[
                    "a `#[nest]` variant reads no query",
                    "a tuple `#[nest]` variant holds its `Nested<_>` field alone",
                ],
            ),
            (
                "returns",
                parse_quote! { enum R { #[nest("/a", returns = bool)] A(Nested<C>) } },
                &["a `#[nest]` variant takes no `returns`: it has no page of its own"],
            ),
            (
                "an entry after the prefix",
                parse_quote! { enum R { #[nest("/a", tabs)] A(Nested<C>) } },
                &["only `branches` may follow the prefix of `#[nest]`"],
            ),
            (
                "an entry after `branches`",
                parse_quote! { enum R { #[nest("/a", branches, tabs)] A(Nested<C>) } },
                &["only `branches` may follow the prefix of `#[nest]`"],
            ),
            (
                "two nest attributes",
                parse_quote! { enum R { #[nest("/a")] #[nest("/b")] A(Nested<C>) } },
                &["a variant takes one `#[nest]` attribute"],
            ),
            (
                "a trailing slash",
                parse_quote! { enum R { #[nest("/a/")] A(Nested<C>) } },
                &["a nest prefix has no trailing `/`: write `/a`"],
            ),
            (
                "a prefix parameter without its field",
                parse_quote! {
                    enum R {
                        #[nest("/a/:x")] A { route: Nested<C> },
                        #[nest("/b/:y")] B(Nested<C>),
                    }
                },
                &[
                    "`:x` names no field of `A`",
                    "`:y` names no field of `B`: a tuple `#[nest]` variant holds its `Nested<_>` \
                     field alone",
                ],
            ),
            (
                "a field without its prefix parameter",
                parse_quote! { enum R { #[nest("/a")] A { x: u8, route: Nested<C> } } },
                &["field `x` is not in the prefix `/a`: add a `:x` segment"],
            ),
            (
                "two prefixes of one shape",
                parse_quote! {
                    enum R {
                        #[nest("/a/:x")] A { x: u8, route: Nested<C> },
                        #[nest("/a/:y")] B { y: u8, route: Nested<C> },
                    }
                },
                &["the prefix `/a/:y` has the same shape as the prefix of `A`, `/a/:x`"],
            ),
        ];
        for (case, input, expected) in cases {
            let Err(refusals) = expand(&input) else {
                panic!("BUG: `{case}` expands");
            };
            let refusals: Vec<String> = refusals
                .into_iter()
                .map(|refusal| refusal.to_string())
                .collect();
            assert_eq!(refusals.len(), expected.len(), "{case}: {refusals:?}");
            for (refusal, expected) in refusals.iter().zip(expected) {
                assert!(refusal.contains(expected), "{case}: {refusal}");
            }
        }
    }

    /// The child types `From` is generated for, in declaration order.
    fn from_impls(input: &DeriveInput) -> Vec<String> {
        let routes = Refusals::collect(|refusals| routes(input, refusals))
            .expect("BUG: the route type reads");
        let widgets: Path = parse_quote!(flui_widgets);
        let nest_expansion = nest::generate(&input.ident, &routes, &widgets);
        let impls: syn::File = syn::parse2(nest_expansion.impls).expect("BUG: the impls parse");
        impls
            .items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Impl(item) => item.trait_.as_ref().and_then(|(path, _)| {
                    let last = path.segments.last()?;
                    (last.ident == "From").then(|| {
                        let arguments = &last.arguments;
                        quote!(#arguments).to_string().replace(' ', "")
                    })
                }),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn from_is_generated_for_a_child_type_one_variant_nests_without_parameters() {
        let cases: [(&str, DeriveInput, &[&str]); 5] = [
            (
                "a parameter prefix beside a plain one",
                parse_quote! {
                    enum R {
                        #[route("/")] Home,
                        #[nest("/settings")] Settings(Nested<SettingsRoute>),
                        #[nest("/org/:org")] Org { org: u32, route: Nested<OrgRoute> },
                    }
                },
                &["<SettingsRoute>"],
            ),
            (
                "two child types",
                parse_quote! {
                    enum R {
                        #[nest("/a")] A(Nested<First>),
                        #[nest("/b")] B { route: Nested<Second> },
                    }
                },
                &["<First>", "<Second>"],
            ),
            (
                "one child type under two prefixes",
                parse_quote! {
                    enum R { #[nest("/me")] Me(Nested<S>), #[nest("/admin")] Admin(Nested<S>) }
                },
                &[],
            ),
            (
                "one child type, one variant with a parameter",
                parse_quote! {
                    enum R {
                        #[nest("/me")] Me(Nested<S>),
                        #[nest("/org/:org")] Org { org: u32, route: Nested<S> },
                    }
                },
                &[],
            ),
            (
                "one name spelled two ways",
                parse_quote! {
                    enum R {
                        #[nest("/me")] Me(Nested<S>),
                        #[nest("/admin")] Admin(Nested<crate::routes::r#S>),
                    }
                },
                &[],
            ),
        ];
        for (case, input, expected) in cases {
            assert_eq!(from_impls(&input), expected, "{case}");
        }
    }
}
