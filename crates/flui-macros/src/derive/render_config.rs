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
    ParenthesizedGenericArguments, Path, PathSegment, Type, TypeFnPtr, parse_quote,
    spanned::Spanned,
};

use super::attribute::{is_named, named, parse_entries, refuse_unread};
use crate::generics::mentions_param;
use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;

/// What the one entry of `#[affects(..)]` names.
const EFFECTS: &str = "`none`, `layout`, `paint`, `layer`, `semantics`, `by = path` or `part`";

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

/// What a change of a `Tracked` or `Stated` field marks.
enum Change {
    /// The `RenderUpdateImpact` constant of this name.
    Marks(&'static str),
    /// What this function answers for the reading before the change and the one after.
    By(Path),
}

/// What a change of a field marks.
enum Affects {
    /// The `RenderUpdateImpact` constant of this name, for a field that differs.
    Constant(&'static str),
    /// The same, at each change that a `Watched` source of the field tells of too.
    Watched(&'static str),
    /// What each change of a value and of its track marks, and the type that judges it.
    Tracked(Change, &'static str),
    /// What this function answers for the shown and the next value.
    By(Path),
    /// What the field, a configuration, says of its own change.
    Part,
    /// The same for a configuration in an `Option`, and the `RenderUpdateImpact` constant of this
    /// name where it arrives or leaves.
    OptionalPart(&'static str),
}

/// Expand `#[derive(RenderConfig)]`.
pub(crate) fn expand(input: &DeriveInput) -> syn::Result<TokenStream> {
    let (fields, memory, kept) = Refusals::collect(|refusals| {
        for attr in named(&input.attrs, "affects") {
            refusals.push(syn::Error::new_spanned(
                attr,
                "`#[affects(..)]` states what a change of one field marks; put it on the field",
            ));
        }
        refuse_unread(input, &["affects", "remembers", "keeps"], refusals);
        let memory = node_state(input, &REMEMBERS, refusals);
        let kept = node_state(input, &KEEPS, refusals);
        let Data::Struct(data) = &input.data else {
            return Err(syn::Error::new(
                input.ident.span(),
                "#[derive(RenderConfig)] requires a struct: a configuration is replaced field by field",
            ));
        };
        let fields = data
            .fields
            .iter()
            .zip(data.fields.members())
            .filter_map(|(field, member)| {
                refuse_cell(field, &member, refusals);
                Some((&field.ty, field_effect(field, &member, refusals)?, member))
            })
            .collect::<Vec<_>>();
        Ok((fields, memory, kept))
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
    let visit = local("visit");
    let mut updates = Vec::with_capacity(fields.len());
    let mut visits = Vec::new();
    for (ty, affects, member) in fields {
        let swap = quote! { ::core::mem::swap(&mut #this.#member, &mut #next.#member); };
        updates.push(match affects {
            Affects::Watched(constant) => {
                let constant = Ident::new(constant, proc_macro2::Span::call_site());
                // Spanned at the field's type: a field that holds sources in another way is
                // reported there.
                let watches = quote_spanned! {ty.span()=>
                    <#ty as #rendering::layout::HoldsWatched>
                };
                visits.push(quote! {
                    #visit(&mut #watches::marking(
                        &mut #this.#member,
                        #rendering::RenderUpdateImpact::#constant,
                    ));
                });
                quote! {
                    if #watches::hand_over(&mut #this.#member, &mut #next.#member) {
                        #swap
                        #impact |= #rendering::RenderUpdateImpact::#constant;
                    }
                }
            }
            Affects::Tracked(change, judge) => {
                let change = match change {
                    Change::Marks(constant) => {
                        let constant = Ident::new(constant, proc_macro2::Span::call_site());
                        quote! {
                            #rendering::layout::at_each_change(
                                #rendering::RenderUpdateImpact::#constant,
                            )
                        }
                    }
                    Change::By(path) => path.into_token_stream(),
                };
                let judge = Ident::new(judge, proc_macro2::Span::call_site());
                // Spanned at the field's type: a value or a track that is none is reported there.
                let judged = quote_spanned! {ty.span()=>
                    #rendering::layout::#judge::new(&mut #this.#member, #change)
                };
                visits.push(quote! { #visit(&mut #judged); });
                quote! { #impact |= #judged.update(&mut #next.#member); }
            }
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
            Affects::Part => {
                if mentions_param(ty, &type_params) {
                    where_clause
                        .predicates
                        .push(parse_quote!(#ty: #rendering::layout::RenderConfig));
                }
                // Spanned at the field's type: a part that is no configuration is reported there.
                let part = quote_spanned! {ty.span()=>
                    <#ty as #rendering::layout::RenderConfig>
                };
                visits.push(quote! { #part::visit_watched(&mut #this.#member, #visit); });
                quote! { #impact |= #part::update(&mut #this.#member, &mut #next.#member); }
            }
            Affects::OptionalPart(presence) => {
                if mentions_param(ty, &type_params) {
                    where_clause
                        .predicates
                        .push(parse_quote!(#ty: #rendering::layout::OptionalPart));
                }
                let presence = Ident::new(presence, proc_macro2::Span::call_site());
                let part = quote_spanned! {ty.span()=>
                    <#ty as #rendering::layout::OptionalPart>
                };
                visits.push(quote! { #part::visit_part(&mut #this.#member, #visit); });
                quote! {
                    #impact |= #part::update_part(
                        &mut #this.#member,
                        &mut #next.#member,
                        #rendering::RenderUpdateImpact::#presence,
                    );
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

    // A type that listens to nothing keeps the empty method of the trait.
    let visit_watched = (!visits.is_empty()).then(|| {
        quote! {
            fn visit_watched(
                &mut self,
                #visit: &mut dyn ::core::ops::FnMut(
                    &mut dyn #rendering::layout::Watches,
                ),
            ) {
                #(#visits)*
            }
        }
    });

    let recall = memory.map_or_else(
        || quote! { () },
        |memory| quote_spanned! {memory.span()=> #rendering::layout::Remembered<#memory> },
    );

    let left = kept.map_or_else(
        || quote! { () },
        |kept| quote_spanned! {kept.span()=> ::core::option::Option<#kept> },
    );

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #rendering::layout::RenderConfig for #name #ty_generics #where_clause {
            type Recall = #recall;
            type Left = #left;

            fn update(&mut self, #next: &mut Self) -> #rendering::RenderUpdateImpact {
                #body
            }

            #visit_watched
        }
    })
}

/// An attribute of the struct that names a type the node holds beside its configuration.
struct NodeState {
    attribute: &'static str,
    /// The refusal of the attribute on a field.
    on_a_field: &'static str,
    /// The refusal of a second one.
    twice: &'static str,
}

const REMEMBERS: NodeState = NodeState {
    attribute: "remembers",
    on_a_field: "`#[remembers(..)]` names what the node remembers between frames; put it on the struct",
    twice: "a node has one memory: name one struct in `#[remembers(..)]`",
};

const KEEPS: NodeState = NodeState {
    attribute: "keeps",
    on_a_field: "`#[keeps(..)]` names what a layout leaves for the hooks; put it on the struct",
    twice: "a layout leaves one value: name one struct in `#[keeps(..)]`",
};

/// The type the attribute names, or `None`, with the refusal recorded where it names none or
/// stands on a field.
fn node_state(input: &DeriveInput, state: &NodeState, refusals: &mut Refusals) -> Option<Type> {
    if let Data::Struct(data) = &input.data {
        for attr in (data.fields.iter()).flat_map(|field| named(&field.attrs, state.attribute)) {
            refusals.push(syn::Error::new_spanned(attr, state.on_a_field));
        }
    }
    let mut given = None;
    for attr in named(&input.attrs, state.attribute) {
        if given.is_some() {
            refusals.push(syn::Error::new_spanned(attr, state.twice));
            continue;
        }
        match attr.parse_args::<Type>() {
            Ok(named) => given = Some(named),
            Err(error) => refusals.push(error),
        }
    }
    given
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
            let constant = |path: &Path| {
                CONSTANTS
                    .iter()
                    .find(|(effect, _)| is_named(path, effect))
                    .map(|(_, constant)| *constant)
            };
            let affects = if is_named(&meta.path, "by") {
                Affects::By(meta.value()?.parse()?)
            } else if is_named(&meta.path, "part") {
                if meta.input.peek(syn::Token![=]) {
                    let presence: Path = meta.value()?.parse()?;
                    let Some(presence) = constant(&presence) else {
                        return Err(syn::Error::new_spanned(
                            presence,
                            format!(
                                "field `{name}`: a part that arrives or leaves marks `none`, `layout`, \
                                 `paint`, `layer` or `semantics`"
                            ),
                        ));
                    };
                    Affects::OptionalPart(presence)
                } else {
                    Affects::Part
                }
            } else if let Some(constant) = constant(&meta.path) {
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
    let (affects, attr) = given.pop()?;
    match affects {
        Affects::Part if is_option(&field.ty) => {
            refusals.push(syn::Error::new_spanned(
                attr,
                format!(
                    "field `{name}` is a part that may be absent: say what its arrival and its \
                     departure mark, as in `part = semantics`"
                ),
            ));
            return None;
        }
        Affects::Part | Affects::OptionalPart(_) => return Some(affects),
        _ => {}
    }
    for (written, judge, is) in [
        ("Tracked", "Judged", "is tracked"),
        ("Stated", "JudgedStated", "states a track"),
    ] {
        if !names(&field.ty, written) {
            continue;
        }
        return match affects {
            Affects::By(path) => Some(Affects::Tracked(Change::By(path), judge)),
            Affects::Constant(constant) if constant != "NONE" => {
                Some(Affects::Tracked(Change::Marks(constant), judge))
            }
            _ => {
                refusals.push(syn::Error::new_spanned(
                    attr,
                    format!(
                        "field `{name}` {is}: each change of its value marks `layout`, \
                         `paint`, `layer`, `semantics` or what a function answers, `by = path`"
                    ),
                ));
                None
            }
        };
    }
    if !names(&field.ty, "Watched") {
        return Some(affects);
    }
    match affects {
        Affects::Constant(constant) if constant != "NONE" => Some(Affects::Watched(constant)),
        _ => {
            refusals.push(syn::Error::new_spanned(
                attr,
                format!(
                    "field `{name}` is watched: a change its source tells of has one mark, \
                     `layout`, `paint`, `layer` or `semantics`"
                ),
            ));
            None
        }
    }
}

/// Whether a written type is an `Option`.
fn is_option(ty: &Type) -> bool {
    matches!(ty, Type::Path(ty) if ty.path.segments.last().is_some_and(|last| last.ident == "Option"))
}

/// Whether a written type is a `Watched`, a `Tracked`, a `Stated` or whatever `name` says, or an `Option`, a
/// `Vec` or another type of them.
fn names(ty: &Type, name: &str) -> bool {
    struct Names<'a>(&'a str, bool);
    impl<'ast> Visit<'ast> for Names<'_> {
        fn visit_path_segment(&mut self, segment: &'ast PathSegment) {
            self.1 |= segment.ident.unraw() == self.0;
            syn::visit::visit_path_segment(self, segment);
        }

        fn visit_type_fn_ptr(&mut self, _: &'ast TypeFnPtr) {}

        fn visit_parenthesized_generic_arguments(
            &mut self,
            _: &'ast ParenthesizedGenericArguments,
        ) {
        }
    }
    let mut names = Names(name, false);
    names.visit_type(ty);
    names.1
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
    use syn::parse_quote;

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
    fn a_memory_is_one_type_named_on_the_struct() {
        let input: DeriveInput = parse_quote! {
            #[remembers(Phase)]
            #[remembers(Other)]
            struct S {
                #[affects(none)]
                #[remembers(Phase)]
                field: f64,
            }
        };
        assert_refused(
            expand(&input),
            &["put it on the struct", "a node has one memory"],
        );
        let unnamed: DeriveInput = parse_quote! {
            #[remembers(8)]
            struct S {}
        };
        assert_refused(expand(&unnamed), &["expected"]);
    }

    #[test]
    fn what_a_layout_leaves_is_one_type_named_on_the_struct() {
        let input: DeriveInput = parse_quote! {
            #[keeps(Rows)]
            #[keeps(Columns)]
            struct S {
                #[affects(none)]
                #[keeps(Rows)]
                field: f64,
            }
        };
        assert_refused(
            expand(&input),
            &["put it on the struct", "a layout leaves one value"],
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
    fn a_watched_field_says_what_a_change_of_its_source_marks() {
        for written in [
            parse_quote!(Watched<ChangeNotifier>),
            parse_quote!(Option<layout::Watched<ChangeNotifier>>),
            parse_quote!(Vec<Watched<ChangeNotifier>>),
        ] {
            let ty: Type = written;
            let input: DeriveInput = parse_quote! {
                struct S {
                    #[affects(none)]
                    silent: #ty,
                    #[affects(by = change)]
                    asked: #ty,
                }
            };
            assert_refused(
                expand(&input),
                &["field `silent` is watched", "field `asked` is watched"],
            );
        }
    }

    #[test]
    fn a_tracked_field_says_what_a_change_marks() {
        let input: DeriveInput = parse_quote! {
            struct S {
                #[affects(none)]
                silent: Tracked<f64>,
                #[affects(layout)]
                placed: layout::Tracked<f64, Fade>,
                #[affects(none)]
                told: Stated<Color, ColorTrack>,
            }
        };
        assert_refused(
            expand(&input),
            &["field `silent` is tracked", "field `told` states a track"],
        );
    }

    #[test]
    fn a_part_that_may_be_absent_says_what_its_presence_marks() {
        let input: DeriveInput = parse_quote! {
            struct S {
                #[affects(part)]
                silent: Option<Box<Label>>,
                #[affects(part = colour)]
                unknown: Option<Label>,
            }
        };
        assert_refused(
            expand(&input),
            &[
                "field `silent` is a part that may be absent",
                "field `unknown`: a part that arrives or leaves marks",
            ],
        );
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
