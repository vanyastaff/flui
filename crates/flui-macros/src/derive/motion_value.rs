//! Codegen for `#[derive(MotionValue)]`.
//!
//! Fields implement `MotionValue`. Their fixed vectors are flattened in
//! declaration order, and their rest distances with them. Interpolation is
//! not written here: `#[derive(Lerp)]` (`super::lerp`) writes it.
//!
//! A field whose written type is `f64` states its unit (ADR-0415 §2):
//! `#[motion(length)]` rests within half a device pixel and
//! `#[motion(fraction)]` within `f64`'s own `0.001`. The derive reads the
//! written type, so an alias of `f64`, or a type written as a macro that
//! expands to one, takes `f64`'s distance unmarked.
//!
//! A field's vector has a concrete width: stable Rust cannot sum associated
//! constants that depend on a generic parameter in an array length, so a field
//! whose type names a type or const parameter is refused. An array length
//! cannot name a lifetime either, so a type with a lifetime parameter is
//! refused whole.

use proc_macro2::TokenStream;
use quote::{quote, quote_spanned};
use syn::ext::IdentExt;
use syn::{Data, DeriveInput, Field, GenericParam, Member, Type, TypePath, spanned::Spanned};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;

/// The unit a field whose written type is `f64` states with `#[motion(..)]`.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    /// `#[motion(length)]`: a length in logical pixels.
    Length,
    /// `#[motion(fraction)]`: a value in its own units.
    Fraction,
}

/// What the entries of `#[motion(..)]` name.
const UNITS: &str = "`length` or `fraction`";

/// Expand `#[derive(MotionValue)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    // Every refusal is recorded before any is reported, so one build shows
    // them all.
    let (fields, units) = Refusals::collect(|refusals| {
        // A field that borrows for a lifetime of the type would put that
        // lifetime into the vector's length, which a constant expression
        // cannot name.
        for lifetime in input.generics.lifetimes() {
            refusals.push(syn::Error::new(
                lifetime.span(),
                "#[derive(MotionValue)] requires a type without lifetime parameters: a vector's width cannot depend on one",
            ));
        }

        let fields = match &input.data {
            Data::Struct(data) if !data.fields.is_empty() => &data.fields,
            _ => {
                return Err(syn::Error::new(
                    input.ident.span(),
                    "#[derive(MotionValue)] requires a struct with at least one field",
                ));
            }
        };

        let parameters: Vec<_> = input
            .generics
            .params
            .iter()
            .filter_map(|param| match param {
                GenericParam::Type(param) => Some(&param.ident),
                GenericParam::Const(param) => Some(&param.ident),
                GenericParam::Lifetime(_) => None,
            })
            .collect();
        for field in fields
            .iter()
            .filter(|field| mentions_param(&field.ty, &parameters))
        {
            refusals.push(syn::Error::new_spanned(
                &field.ty,
                "#[derive(MotionValue)] requires concrete field types; stable Rust cannot sum generic-dependent vector widths",
            ));
        }
        for attr in named(&input.attrs, "motion") {
            refusals.push(syn::Error::new_spanned(
                attr,
                "`#[motion(..)]` states the unit of a field whose written type is `f64`; put it on that field",
            ));
        }
        refuse_unread(input, &["motion"], refusals);
        let units: Vec<Option<Unit>> = fields
            .iter()
            .zip(fields.members())
            .map(|(field, member)| field_unit(field, &member, refusals))
            .collect();
        Ok((fields, units))
    })?;

    // Shape errors above are reported before the runtime path is needed, so
    // they do not depend on the consumer's manifest.
    let runtime = crate::runtime_path::Runtime::Animation.resolve(input.ident.span())?;
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    // The locals and parameters of the generated methods.
    let vector = local("vector");
    let index = local("index");
    let this = receiver();
    let mut width = quote!(0usize);
    let mut reads = Vec::with_capacity(fields.len());
    let mut distances = Vec::with_capacity(fields.len());
    let mut writes = Vec::with_capacity(fields.len());
    for ((field, member), unit) in fields.iter().zip(fields.members()).zip(units) {
        let ty = &field.ty;
        let component_count = quote_spanned! {ty.span()=>
            <<#ty as #runtime::MotionValue>::Vector as #runtime::AnimationVector>::COMPONENTS
        };
        let start = width;
        let end = quote!(#start + #component_count);
        // Each piece is spanned at the field's type and names the field's
        // vector only through that type, never through a local: rustc reports
        // a field that is not a motion value once, at the field. A local of the
        // vector's type would carry the same failure to wherever it is read.
        // A type a `macro_rules!` passes as a `ty` fragment is reported at the
        // caller's type and again at the fragment, since rustc keeps both spans.
        reads.push(quote_spanned! {ty.span()=>
            #vector[#start..#end].copy_from_slice(::core::convert::AsRef::<[f64]>::as_ref(
                &<#ty as #runtime::MotionValue>::to_vector(&#this.#member),
            ));
        });
        // A length's one component rests within half a device pixel; any other
        // field, a fraction included, takes its own converter's distances.
        let field_distances = match unit {
            Some(Unit::Length) => quote_spanned! {ty.span()=>
                [#runtime::RestDistance::DevicePixels(#runtime::REST_DEVICE_PIXELS)]
            },
            Some(Unit::Fraction) | None => quote_spanned! {ty.span()=>
                <#ty as #runtime::MotionValue>::rest_distances()
            },
        };
        distances.push(quote_spanned! {ty.span()=>
            #vector[#start..#end].copy_from_slice(
                ::core::convert::AsRef::<[#runtime::RestDistance]>::as_ref(&#field_distances),
            );
        });
        // `member: value` initialises a named field and a tuple field alike.
        writes.push(quote_spanned! {ty.span()=>
            #member: <#ty as #runtime::MotionValue>::from_vector(
                ::core::array::from_fn(|#index| #vector[#start + #index]),
            )
        });
        width = end;
    }

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #runtime::MotionValue for #name #ty_generics #where_clause {
            type Vector = [f64; #width];

            #[inline]
            fn to_vector(&self) -> Self::Vector {
                let mut #vector = [0.0; #width];
                #(#reads)*
                #vector
            }

            #[inline]
            fn from_vector(#vector: Self::Vector) -> Self {
                Self { #(#writes),* }
            }

            fn rest_distances(
            ) -> <Self::Vector as #runtime::AnimationVector>::Each<#runtime::RestDistance> {
                // Every entry is written below, one field's distances at a time.
                let mut #vector = [#runtime::RestDistance::Units(1.0); #width];
                #(#distances)*
                #vector
            }
        }
    })
}

/// The unit `field` states, recording each refusal: `None` for a field of
/// another type than `f64`, which takes its converter's distances.
fn field_unit(field: &Field, member: &Member, refusals: &mut Refusals) -> Option<Unit> {
    let name = match member {
        Member::Named(ident) => ident.unraw().to_string(),
        Member::Unnamed(index) => index.index.to_string(),
    };
    let mut given: Vec<(Unit, &syn::Attribute)> = Vec::new();
    // An empty list is refused with this, so it names the field too.
    let expected = format!("{UNITS} for field `{name}`");
    for attr in named(&field.attrs, "motion") {
        parse_entries(attr, &expected, refusals, |meta, _| {
            let unit = if is_named(&meta.path, "length") {
                Unit::Length
            } else if is_named(&meta.path, "fraction") {
                Unit::Fraction
            } else {
                return Err(meta.error(format!("field `{name}`: `#[motion(..)]` takes {UNITS}")));
            };
            // A key followed by a value (`length = 2.0`) is refused here, so
            // the refusal names the field.
            if !(meta.input.is_empty() || meta.input.peek(syn::Token![,])) {
                return Err(meta.error(format!(
                    "field `{name}`: `#[motion(..)]` takes {UNITS} with no value"
                )));
            }
            given.push((unit, attr));
            Ok(())
        });
    }
    let written_f64 = is_f64(&field.ty);
    if !written_f64 {
        for (_, attr) in &given {
            refusals.push(syn::Error::new_spanned(
                attr,
                format!(
                    "field `{name}`: `#[motion(..)]` states the unit of a field whose written \
                     type is `f64`; a field of another type takes its converter's rest distances"
                ),
            ));
        }
        return None;
    }
    // A field whose only key was refused has its refusal already; asking it
    // for a unit again would report one mistake twice.
    let marked = named(&field.attrs, "motion").next().is_some();
    match given.as_slice() {
        [] if marked => None,
        [] => {
            refusals.push(syn::Error::new_spanned(
                &field.ty,
                format!(
                    "field `{name}` is an `f64`: state its unit with `#[motion(length)]` (a length \
                     in logical pixels, resting within half a device pixel) or \
                     `#[motion(fraction)]` (resting within 0.001)"
                ),
            ));
            None
        }
        [(unit, _)] => Some(*unit),
        [_, (_, attr), ..] => {
            refusals.push(syn::Error::new_spanned(
                attr,
                format!(
                    "field `{name}` takes one of `#[motion(length)]` and `#[motion(fraction)]`"
                ),
            ));
            None
        }
    }
}

/// Whether `ty` is written `f64`, `core::primitive::f64` or
/// `std::primitive::f64`. An alias is a path the derive cannot resolve, and a
/// type macro is tokens it does not expand.
fn is_f64(ty: &Type) -> bool {
    match ty {
        Type::Group(group) => is_f64(&group.elem),
        Type::Paren(paren) => is_f64(&paren.elem),
        Type::Path(TypePath {
            qself: None, path, ..
        }) => {
            let plain = path
                .segments
                .iter()
                .all(|segment| segment.arguments.is_none());
            let names: Vec<String> = path
                .segments
                .iter()
                .map(|segment| segment.ident.unraw().to_string())
                .collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            plain
                && matches!(
                    names.as_slice(),
                    ["f64"] | ["core" | "std", "primitive", "f64"]
                )
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use syn::parse_quote;

    use super::*;
    use crate::refusals::assert_refused;

    /// A shape the derive cannot convert is refused before the runtime crate
    /// is looked up, which this crate's own manifest does not name.
    #[test]
    fn a_shape_without_a_fixed_vector_is_refused() {
        let cases: [(&str, DeriveInput, &str); 7] = [
            (
                "a field of a type parameter spelled raw",
                parse_quote! { struct V<T> { a: r#T } },
                "requires concrete field types",
            ),
            (
                "an enum",
                parse_quote! { enum V { A(f64) } },
                "requires a struct with at least one field",
            ),
            (
                "a unit struct",
                parse_quote! { struct V; },
                "requires a struct with at least one field",
            ),
            (
                "an empty struct",
                parse_quote! { struct V {} },
                "requires a struct with at least one field",
            ),
            (
                "a field of a type parameter",
                parse_quote! { struct V<T> { a: f64, b: T } },
                "requires concrete field types",
            ),
            (
                "a field sized by a const parameter",
                parse_quote! { struct V<const N: usize>([f64; N]); },
                "requires concrete field types",
            ),
            (
                "a lifetime parameter",
                parse_quote! { struct V<'a>(f64, ::core::marker::PhantomData<&'a ()>); },
                "requires a type without lifetime parameters",
            ),
        ];
        for (case, input, expected) in cases {
            let error = match expand(&input) {
                Ok(_) => panic!("BUG: `{case}` expands"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains(expected), "{case}: {error}");
        }
    }

    #[test]
    fn every_refusal_of_a_converted_type_is_reported_in_one_build() {
        let input: DeriveInput = parse_quote! {
            struct S<'a, T>(T, [T; 2], PhantomData<&'a ()>);
        };
        assert_refused(
            expand(&input),
            &[
                "requires a type without lifetime parameters",
                "requires concrete field types",
                "requires concrete field types",
            ],
        );
    }

    /// Each way a field can miss or misstate its unit is refused once, naming
    /// the field, in one build; every spelling of `f64` needs a unit.
    #[test]
    fn a_field_written_f64_states_one_unit() {
        let input: DeriveInput = parse_quote! {
            #[motion(length)]
            struct S {
                plain: f64,
                spelled: ::core::primitive::f64,
                #[motion(angle)]
                unknown: f64,
                #[motion(length)]
                tint: Color,
                #[motion(length, fraction)]
                both: f64,
                #[motion(fraction)]
                #[motion(length)]
                twice: std::primitive::f64,
                #[motion(length)]
                r#raw: f64,
                #[motion(length = 2.0)]
                valued: f64,
                #[motion()]
                empty: f64,
            }
        };
        assert_refused(
            expand(&input),
            &[
                "put it on that field",
                "field `plain` is an `f64`",
                "field `spelled` is an `f64`",
                "field `unknown`: `#[motion(..)]` takes",
                "field `tint`: `#[motion(..)]` states the unit",
                "field `both` takes one of",
                "field `twice` takes one of",
                "field `valued`: `#[motion(..)]` takes `length` or `fraction` with no value",
                "the list is empty; expected `length` or `fraction` for field `empty`",
            ],
        );
    }
}
