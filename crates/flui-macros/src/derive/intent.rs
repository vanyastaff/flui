//! Codegen for `#[derive(Intent)]` (ADR-0526 §1).
//!
//! A field marked `#[argument(...)]` is open: a caller that is no person may set it. The derive writes the
//! two methods of `Intent` that say so, `arguments` with what each open field takes and holds, and
//! `with_arguments`, which reads a call's values into a copy. The bounds are the author's expressions over
//! `self`, pasted into `arguments` alone: the copy is judged by its own `arguments`, so there is one place
//! that says them.

use proc_macro2::TokenStream;
use quote::{ToTokens, quote, quote_spanned};
use syn::ext::IdentExt;
use syn::meta::ParseNestedMeta;
use syn::spanned::Spanned;
use syn::{
    Attribute, Data, DeriveInput, Expr, ExprLit, Field, GenericArgument, Lit, LitStr, Meta, Path,
    PathArguments, Type, parse_quote,
};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;

/// The entries an `#[argument(...)]` list takes, as a refusal names them.
const ENTRIES: &str = "`least`, `most`, `one_of`, `parse` or `like`";

/// What `#[argument(...)]` says of a field.
#[derive(Default)]
struct Entries {
    least: Option<Expr>,
    most: Option<Expr>,
    one_of: Option<Expr>,
    parse: Option<Path>,
    like: Option<LitStr>,
}

/// How a call's value becomes the field's.
enum Reading {
    /// By the field type's `Argument`.
    Argument,
    /// By the `FromStr` of the field's type.
    Parsed { like: LitStr },
    /// By the `FromStr` of `T`, in a field written `Option<T>`.
    ParsedOption { like: LitStr },
}

/// A field marked `#[argument]`.
struct Open<'a> {
    field: &'a Field,
    /// The field's name without `r#`, by which a call gives it.
    name: String,
    description: String,
    reading: Reading,
    least: Option<Expr>,
    most: Option<Expr>,
    one_of: Option<Expr>,
}

/// Expand `#[derive(Intent)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let open = Refusals::collect(|refusals| {
        refuse_unread(input, &["argument"], refusals);
        Ok(open_fields(input, refusals))
    })?;
    let widgets = crate::runtime_path::Runtime::Widgets.resolve(input.ident.span())?;
    let name = &input.ident;
    let params: Vec<_> = input
        .generics
        .type_params()
        .map(|param| &param.ident)
        .collect();
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    if open.is_empty() {
        return Ok(quote! {
            #[automatically_derived]
            impl #impl_generics #widgets::Intent for #name #ty_generics #where_clause {}
        });
    }

    let arguments = quote!(#widgets::arguments);
    let mut where_clause = where_clause.cloned().unwrap_or_else(|| parse_quote!(where));
    for open in open
        .iter()
        .filter(|open| matches!(open.reading, Reading::Argument))
    {
        let ty = &open.field.ty;
        if mentions_param(ty, &params) {
            where_clause
                .predicates
                .push(parse_quote!(#ty: #arguments::Argument));
        }
    }
    let filled = open.iter().map(|open| open.filled(&arguments));
    let (this, given, reader, made) = (receiver(), local("given"), local("reader"), local("made"));
    let read = open.iter().map(|open| open.read(&reader, &made));
    // Spanned at the first mark, which is what asks for a copy.
    let marked = open[0].field.span();
    let copy = quote_spanned! {marked=> <Self as ::core::clone::Clone>::clone(#this) };
    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #widgets::Intent for #name #ty_generics #where_clause {
            fn arguments(&self) -> ::core::result::Result<
                ::std::vec::Vec<#arguments::ArgumentForm>,
                #arguments::WrongArguments,
            > {
                #arguments::arguments_of([#(#filled),*])
            }

            fn with_arguments(&self, #given: &#arguments::ArgumentValues) -> ::core::result::Result<
                ::core::option::Option<::std::rc::Rc<dyn #widgets::Intent>>,
                #arguments::WrongArguments,
            > {
                let ::core::option::Option::Some(mut #reader) = #arguments::ArgumentReader::new(#given) else {
                    return ::core::result::Result::Ok(::core::option::Option::None);
                };
                let mut #made = #copy;
                #(#read)*
                #reader.finish(
                    #widgets::Intent::arguments(&#made),
                    || #widgets::Intent::arguments(#this),
                )?;
                ::core::result::Result::Ok(::core::option::Option::Some(::std::rc::Rc::new(#made)))
            }
        }
    })
}

impl Open<'_> {
    /// The expression that describes the field with what it holds, inside `arguments`.
    fn filled(&self, arguments: &TokenStream) -> TokenStream {
        let Self {
            name, description, ..
        } = self;
        let member = &self.field.ident;
        let this = receiver();
        let span = self.field.ty.span();
        let field = match &self.reading {
            Reading::Argument => quote_spanned! {span=>
                #arguments::OpenField::new(#name, #description, &#this.#member)
            },
            Reading::Parsed { like } => quote_spanned! {span=>
                #arguments::ParsedField::new(#name, #description, &#this.#member, #like)
            },
            Reading::ParsedOption { like } => quote_spanned! {span=>
                #arguments::ParsedField::optional(
                    #name, #description, ::core::option::Option::as_ref(&#this.#member), #like,
                )
            },
        };
        let least = self
            .least
            .as_ref()
            .map(|bound| quote_spanned! {bound.span()=> .least(#bound) });
        let most = self
            .most
            .as_ref()
            .map(|bound| quote_spanned! {bound.span()=> .most(#bound) });
        let one_of = self.one_of.as_ref();
        let one_of = one_of.map(|choices| quote_spanned! {choices.span()=> .one_of(&(#choices)) });
        quote! { #field #least #most #one_of .filled() }
    }

    /// The statement that reads what a call gives for the field, inside `with_arguments`.
    fn read(&self, reader: &impl ToTokens, made: &impl ToTokens) -> TokenStream {
        let (name, member) = (&self.name, &self.field.ident);
        let read = match self.reading {
            Reading::Argument => quote!(read),
            Reading::Parsed { .. } => quote!(parse),
            Reading::ParsedOption { .. } => quote!(parse_optional),
        };
        quote_spanned! {self.field.ty.span()=> #reader.#read(#name, &mut #made.#member); }
    }
}

/// The fields of `input` marked `#[argument]`, refusing a mark that opens nothing.
fn open_fields<'a>(input: &'a DeriveInput, refusals: &mut Refusals) -> Vec<Open<'a>> {
    refuse_marks(&input.attrs, "a type", refusals);
    match &input.data {
        Data::Struct(data) => data
            .fields
            .iter()
            .filter_map(|field| open_field(field, refusals))
            .collect(),
        Data::Enum(data) => {
            for variant in &data.variants {
                refuse_marks(&variant.attrs, "a variant", refusals);
                for field in &variant.fields {
                    refuse_marks(&field.attrs, "a field of a variant", refusals);
                }
            }
            Vec::new()
        }
        Data::Union(data) => {
            for field in &data.fields.named {
                refuse_marks(&field.attrs, "a field of a union", refusals);
            }
            Vec::new()
        }
    }
}

fn refuse_marks(attrs: &[Attribute], place: &str, refusals: &mut Refusals) {
    for mark in named(attrs, "argument") {
        refusals.push(syn::Error::new_spanned(
            mark,
            format!("`#[argument]` opens a named field of a struct, not {place}"),
        ));
    }
}

fn open_field<'a>(field: &'a Field, refusals: &mut Refusals) -> Option<Open<'a>> {
    let mut marks = named(&field.attrs, "argument");
    let mark = marks.next()?;
    if let Some(second) = marks.next() {
        refusals.push(syn::Error::new_spanned(
            second,
            "the field is already marked `#[argument]`",
        ));
    }
    let Some(ident) = &field.ident else {
        refusals.push(syn::Error::new_spanned(
            mark,
            "a call gives an argument by the name of its field, and this field has none",
        ));
        return None;
    };
    let mut entries = Entries::default();
    let refused = refusals.refused(|refusals| {
        // `#[argument]` alone opens the field with the bounds of its type.
        if !matches!(mark.meta, Meta::Path(_)) {
            parse_entries(mark, ENTRIES, refusals, |meta, _| entries.entry(&meta));
        }
    });
    if refused {
        return None;
    }
    let Entries {
        least,
        most,
        one_of,
        parse,
        like,
    } = entries;
    if let (Some(choices), Some(bound)) = (&one_of, least.as_ref().or(most.as_ref())) {
        let mut error = syn::Error::new_spanned(
            bound,
            "`one_of` lists every value there is, so it has no bounds",
        );
        error.combine(syn::Error::new_spanned(
            choices,
            "the values are listed here",
        ));
        refusals.push(error);
    }
    let reading = match (parse, like) {
        (None, None) => Reading::Argument,
        (None, Some(like)) => {
            refusals.push(syn::Error::new_spanned(
                like,
                "`like` shows how a text that is parsed is written: add `parse`",
            ));
            return None;
        }
        (Some(parse), None) if one_of.is_none() => {
            refusals.push(syn::Error::new_spanned(
                parse,
                "nothing says how a text for this field is written: add `like = \"…\"`, one text it reads",
            ));
            return None;
        }
        (Some(_), like) => {
            // Where the values are listed they show how one is written.
            let like = like.unwrap_or_else(|| LitStr::new("", field.ty.span()));
            if is_option(&field.ty) {
                Reading::ParsedOption { like }
            } else {
                Reading::Parsed { like }
            }
        }
    };
    Some(Open {
        field,
        name: ident.unraw().to_string(),
        description: description(&field.attrs),
        reading,
        least,
        most,
        one_of,
    })
}

impl Entries {
    fn entry(&mut self, meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
        /// Sets `slot` once.
        fn set<T>(slot: &mut Option<T>, value: T, meta: &ParseNestedMeta<'_>) -> syn::Result<()> {
            if slot.replace(value).is_some() {
                return Err(meta.error("given twice"));
            }
            Ok(())
        }

        if is_named(&meta.path, "least") {
            set(&mut self.least, meta.value()?.parse()?, meta)
        } else if is_named(&meta.path, "most") {
            set(&mut self.most, meta.value()?.parse()?, meta)
        } else if is_named(&meta.path, "one_of") {
            set(&mut self.one_of, meta.value()?.parse()?, meta)
        } else if is_named(&meta.path, "parse") {
            set(&mut self.parse, meta.path.clone(), meta)
        } else if is_named(&meta.path, "like") {
            set(&mut self.like, meta.value()?.parse()?, meta)
        } else {
            Err(meta.error(format!("expected {ENTRIES}")))
        }
    }
}

/// Whether `ty` is written `Option<T>`, by its last segment, as clap reads a field: a macro sees spellings
/// and not types.
fn is_option(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    path.path.segments.last().is_some_and(|segment| {
        let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
            return false;
        };
        segment.ident.unraw() == "Option"
            && matches!(arguments.args.first(), Some(GenericArgument::Type(_)))
    })
}

/// The doc comment of `attrs`, a line for each of its paragraphs.
fn description(attrs: &[Attribute]) -> String {
    let lines = named(attrs, "doc").filter_map(|attr| match &attr.meta {
        Meta::NameValue(doc) => match &doc.value {
            Expr::Lit(ExprLit {
                lit: Lit::Str(text),
                ..
            }) => Some(text.value()),
            _ => None,
        },
        _ => None,
    });
    let mut description = String::new();
    for line in lines.flat_map(|text| {
        text.split('\n')
            .map(|line| line.trim().to_owned())
            .collect::<Vec<_>>()
    }) {
        match (line.is_empty(), description.chars().last()) {
            (true, Some(last)) if last != '\n' => description.push('\n'),
            (true, _) => {}
            (false, last) => {
                if last.is_some_and(|last| last != '\n') {
                    description.push(' ');
                }
                description.push_str(&line);
            }
        }
    }
    description.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refusals::assert_refused;

    fn read(input: &DeriveInput) -> syn::Result<Vec<Open<'_>>> {
        Refusals::collect(|refusals| {
            refuse_unread(input, &["argument"], refusals);
            Ok(open_fields(input, refusals))
        })
    }

    /// Every wrong mark is told in one build, each with what is written in its place.
    #[test]
    fn a_mark_that_opens_nothing_is_refused() {
        let cases: [(DeriveInput, &[&str]); 9] = [
            (
                parse_quote!(
                    #[argument]
                    struct S {
                        a: u32,
                    }
                ),
                &["not a type"],
            ),
            (
                parse_quote!(
                    enum E {
                        #[argument]
                        A {
                            #[argument]
                            a: u32,
                        },
                    }
                ),
                &["not a variant", "not a field of a variant"],
            ),
            (
                parse_quote!(
                    struct S(#[argument] u32);
                ),
                &["this field has none"],
            ),
            (
                parse_quote!(
                    struct S {
                        #[argument]
                        #[argument]
                        a: u32,
                        #[argument()]
                        b: u32,
                    }
                ),
                &["already marked", "the list is empty"],
            ),
            (
                parse_quote!(
                    struct S {
                        #[argument(least = 1, least = 2, mots = 3)]
                        a: u32,
                    }
                ),
                &["given twice", "expected `least`"],
            ),
            (
                parse_quote!(
                    struct S {
                        #[argument(parse)]
                        a: Date,
                    }
                ),
                &["how a text for this field is written"],
            ),
            (
                parse_quote!(
                    struct S {
                        #[argument(like = "a")]
                        a: String,
                    }
                ),
                &["add `parse`"],
            ),
            (
                parse_quote!(
                    struct S {
                        #[argument(one_of = self.all, most = 2)]
                        a: u32,
                    }
                ),
                &["it has no bounds", "listed here"],
            ),
            (
                parse_quote!(
                    struct S {
                        a: fn(#[argument] u32),
                    }
                ),
                &["does nothing here"],
            ),
        ];
        for (input, expected) in cases {
            assert_refused(read(&input), expected);
        }
    }

    /// A field is read by its own type unless `parse` is written, and then by what an `Option` holds.
    #[test]
    fn an_open_field_is_read_by_its_type_or_its_text() {
        let input: DeriveInput = parse_quote! {
            struct S {
                closed: Rc<Thing>,
                #[argument] count: u32,
                #[argument(least = 1, most = self.stock)] r#type: Option<u32>,
                #[argument(parse, like = "2027-01-31")] day: Date,
                #[argument(parse, like = "2027-01-31")] later: std::option::Option<Date>,
                #[argument(parse, one_of = self.days)] listed: Date,
            }
        };
        let open = match read(&input) {
            Ok(open) => open,
            Err(error) => panic!("BUG: the input is read: {error}"),
        };
        let read: Vec<(&str, &str)> = open
            .iter()
            .map(|open| {
                let reading = match &open.reading {
                    Reading::Argument => "argument",
                    Reading::Parsed { .. } => "parsed",
                    Reading::ParsedOption { .. } => "parsed option",
                };
                (open.name.as_str(), reading)
            })
            .collect();
        assert_eq!(
            read,
            [
                ("count", "argument"),
                ("type", "argument"),
                ("day", "parsed"),
                ("later", "parsed option"),
                ("listed", "parsed"),
            ]
        );
    }

    #[test]
    fn the_doc_comment_is_the_description() {
        let field: Field = parse_quote! {
            /// How many of them,
            /// of those in stock.
            ///
            /// At least one.
            #[argument]
            count: u32
        };
        assert_eq!(
            description(&field.attrs),
            "How many of them, of those in stock.\nAt least one."
        );
        let bare: Field = parse_quote!(count: u32);
        assert_eq!(description(&bare.attrs), "");
    }
}
