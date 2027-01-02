//! `#[component]`: a view written as one function.
//!
//! The function's parameters are the view's fields, a parameter marked
//! `#[state(..)]` is a field of its state, and its body is `build`. The
//! expansion is the struct, its derive and the authoring traits an author
//! would write by hand, so the element, the equal-view skip, the key and the
//! reload of such a view are those of any other (ADR-0649).
//!
//! State stands in the signature and nowhere else. A call in the body that
//! made state would be told apart from its neighbours by its order or its
//! place in the source, and a branch or a loop around it would mix them up; a
//! parameter cannot stand in a branch.

use proc_macro2::{Ident, TokenStream};
use quote::{ToTokens, format_ident, quote};
use syn::ext::IdentExt as _;
use syn::spanned::Spanned as _;
use syn::{
    Attribute, Expr, FnArg, GenericParam, ItemFn, Pat, PatType, Token, Type, TypeParamBound,
    TypeReference, parse_quote,
};

use crate::hygiene::{local, receiver};
use crate::refusals::Refusals;
use crate::runtime_path::Runtime;

/// What the author writes, shown by a refusal that asks for another shape.
const SHAPE: &str = "`fn Name(ctx: &dyn BuildContext, ..) -> impl IntoView`";

/// One parameter of the component, as the body sees it and as a struct holds it.
struct Field<'a> {
    /// The attributes that go on with the field: its documentation, `#[view(..)]`.
    attrs: Vec<&'a Attribute>,
    mutability: Option<&'a Token![mut]>,
    name: &'a Ident,
    /// The type in the signature, which is the type of the name in the body.
    written: &'a Type,
    /// The type the struct holds: `written`, or what a reference refers to.
    held: TokenStream,
}

impl Field<'_> {
    /// Binds the field's name to the type the signature gives it: a reference
    /// borrows from `holder` for the build, a value is a clone.
    fn bind(&self, holder: &TokenStream, unused: bool) -> TokenStream {
        let Self {
            mutability,
            name,
            written,
            ..
        } = self;
        let may_be_unused = unused.then(|| {
            quote! {
                #[allow(
                    unused_variables,
                    unused_mut,
                    reason = "an initial state or the view's key reads it"
                )]
            }
        });
        let value = if borrowed(written).is_some() {
            quote! { &#holder.#name }
        } else {
            quote! { ::core::clone::Clone::clone(&#holder.#name) }
        };
        quote! { #may_be_unused let #mutability #name: #written = #value; }
    }
}

/// A parameter marked `#[state(..)]`.
struct State<'a> {
    field: Field<'a>,
    /// The expression that makes it, run once when the element mounts.
    initial: Expr,
}

/// The parts of a component's signature.
#[derive(Default)]
struct Parameters<'a> {
    ctx: Option<&'a PatType>,
    fields: Vec<Field<'a>>,
    states: Vec<State<'a>>,
}

/// The function's own attributes, by what each of them describes.
#[derive(Default)]
struct Attributes<'a> {
    /// Of the view's type: documentation, derives, `#[view(..)]`.
    view: Vec<&'a Attribute>,
    /// Lint levels, which hold for everything the function becomes.
    levels: Vec<&'a Attribute>,
    /// `#[expect(..)]`, which has to be met and so speaks of the body alone.
    expected: Vec<&'a Attribute>,
}

/// Expand `#[component]` on `item`, with `args` the attribute's own tokens.
pub(crate) fn expand(args: &TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let function: ItemFn = syn::parse2(item).map_err(|error| {
        syn::Error::new(
            error.span(),
            format!("`#[component]` marks a function, {SHAPE}: {error}"),
        )
    })?;
    let (attributes, parameters) = Refusals::collect(|refusals| {
        if !args.is_empty() {
            refusals.push(syn::Error::new_spanned(
                args,
                "`#[component]` takes no arguments; `#[view(..)]` under it says more of the view",
            ));
        }
        check_signature(&function, refusals);
        let attributes = Attributes::of(&function, refusals);
        let parameters = Parameters::of(&function, refusals);
        Ok((attributes, parameters))
    })?;
    let runtime = Runtime::View.resolve(function.sig.ident.span())?;
    Ok(emit(&function, &attributes, &parameters, &runtime))
}

/// A component is a plain function that returns a view.
fn check_signature(function: &ItemFn, refusals: &mut Refusals) {
    let sig = &function.sig;
    let mut refuse = |at: &dyn ToTokens, what: &str| {
        refusals.push(syn::Error::new_spanned(
            at,
            format!("a component {what}: write {SHAPE}"),
        ));
    };
    if let Some(asyncness) = &sig.asyncness {
        refuse(asyncness, "cannot be `async`, a build is synchronous");
    }
    if let Some(constness) = &sig.constness {
        refuse(constness, "cannot be `const`");
    }
    if let syn::Safety::Unsafe(unsafety) = &sig.safety {
        refuse(unsafety, "cannot be `unsafe`");
    }
    if let Some(abi) = &sig.abi {
        refuse(abi, "cannot name an ABI");
    }
    if let Some(variadic) = &sig.variadic {
        refuse(variadic, "cannot be variadic");
    }
    for lifetime in sig.generics.lifetimes() {
        refuse(lifetime, "holds its values and has no lifetime parameter");
    }
    if matches!(sig.output, syn::ReturnType::Default) {
        refuse(&sig.ident, "returns the view it builds");
    }
}

impl<'a> Attributes<'a> {
    fn of(function: &'a ItemFn, refusals: &mut Refusals) -> Self {
        let mut attributes = Self::default();
        for attr in &function.attrs {
            let path = attr.path();
            let is = |names: &[&str]| names.iter().any(|name| path.is_ident(name));
            if is(&["doc", "derive", "view", "cfg_attr"]) {
                attributes.view.push(attr);
            } else if is(&["allow", "warn", "deny", "forbid"]) {
                attributes.levels.push(attr);
            } else if is(&["expect"]) {
                attributes.expected.push(attr);
            } else {
                refusals.push(syn::Error::new_spanned(
                    attr,
                    "under `#[component]` stand documentation, `#[derive(..)]`, `#[view(..)]` \
                     and lint levels; a `#[cfg(..)]` goes above it, and this attribute would do \
                     nothing",
                ));
            }
        }
        attributes
    }
}

impl<'a> Parameters<'a> {
    fn of(function: &'a ItemFn, refusals: &mut Refusals) -> Self {
        let mut parameters = Self::default();
        let mut names: Vec<&Ident> = Vec::new();
        for (place, argument) in function.sig.inputs.iter().enumerate() {
            let argument = match argument {
                FnArg::Typed(argument) => argument,
                FnArg::Receiver(receiver) => {
                    refusals.push(syn::Error::new_spanned(
                        receiver,
                        "a component has no `self`: each field of the view is a parameter",
                    ));
                    continue;
                }
            };
            if is_build_context(&argument.ty) {
                if let Some(attr) = argument.attrs.first() {
                    refusals.push(syn::Error::new_spanned(
                        attr,
                        "the build context takes no attribute",
                    ));
                } else if place == 0 {
                    if let Pat::Ident(ctx) = &*argument.pat {
                        names.push(&ctx.ident);
                    }
                    parameters.ctx = Some(argument);
                } else {
                    refusals.push(syn::Error::new_spanned(
                        argument,
                        "the build context is a component's first parameter",
                    ));
                }
                continue;
            }
            if let Some(parameter) = refusals.value(Parameter::of(argument)) {
                let name = match &parameter {
                    Parameter::Field(field) => field.name,
                    Parameter::State(state) => state.field.name,
                };
                if names.contains(&name) {
                    refusals.push(syn::Error::new_spanned(
                        name,
                        format!("`{name}` names two parameters"),
                    ));
                }
                names.push(name);
                match parameter {
                    Parameter::Field(field) => parameters.fields.push(field),
                    Parameter::State(state) => parameters.states.push(state),
                }
            }
        }
        parameters
    }
}

/// A parameter after the build context.
enum Parameter<'a> {
    Field(Field<'a>),
    State(State<'a>),
}

impl<'a> Parameter<'a> {
    fn of(argument: &'a PatType) -> syn::Result<Self> {
        let (mutability, name) = match &*argument.pat {
            Pat::Ident(pat) if pat.by_ref.is_none() && pat.subpat.is_none() => {
                (pat.mutability.as_ref(), &pat.ident)
            }
            pat => {
                return Err(syn::Error::new_spanned(
                    pat,
                    "a component's parameter is a field and has a plain name; take it apart in \
                     the body",
                ));
            }
        };
        let (state, attrs): (Vec<_>, Vec<_>) = argument
            .attrs
            .iter()
            .partition(|attr| attr.path().is_ident("state"));
        for attr in &attrs {
            let path = attr.path();
            let is_lost = if state.is_empty() {
                path.is_ident("cfg") || path.is_ident("cfg_attr")
            } else {
                !path.is_ident("doc") && !path.is_ident("view")
            };
            if is_lost {
                return Err(syn::Error::new_spanned(
                    attr,
                    "a field passes the attributes of its derives on and a state keeps its \
                     documentation; this attribute would be lost",
                ));
            }
        }
        if let Some(cell) = cell_by_value(&argument.ty) {
            return Err(syn::Error::new_spanned(
                &argument.ty,
                format!(
                    "a value is a clone made for each build, so what the body writes into this \
                     `{cell}` is lost: take `&{cell}<..>`"
                ),
            ));
        }
        let field = Field {
            attrs,
            mutability,
            name,
            written: &argument.ty,
            held: held_type(&argument.ty)?,
        };
        let Some((attr, more)) = state.split_first() else {
            return Ok(Self::Field(field));
        };
        if let Some(second) = more.first() {
            return Err(syn::Error::new_spanned(
                second,
                "a parameter has one `#[state(..)]`",
            ));
        }
        if let Some(view) = field.attrs.iter().find(|attr| attr.path().is_ident("view")) {
            return Err(syn::Error::new_spanned(
                view,
                "`#[view(..)]` marks a field the parent gives; a state is the view's own",
            ));
        }
        let initial = attr.parse_args().map_err(|error| {
            syn::Error::new(
                attr.span(),
                format!(
                    "`#[state(..)]` holds the expression that makes the state, as \
                     `#[state(ctx.signal(0))]`: {error}"
                ),
            )
        })?;
        Ok(Self::State(State { field, initial }))
    }
}

/// `ty` without its parentheses and without the invisible group a `macro_rules!` puts around a
/// type it was given.
fn bare(mut ty: &Type) -> &Type {
    loop {
        ty = match ty {
            Type::Group(inner) => &inner.elem,
            Type::Paren(inner) => &inner.elem,
            _ => return ty,
        };
    }
}

/// The cell of the standard library that `ty` is by value.
fn cell_by_value(ty: &Type) -> Option<&Ident> {
    let Type::Path(path) = bare(ty) else {
        return None;
    };
    let last = path.path.segments.last()?;
    // An application's own `Cell`, of a board or a table, has no parameter.
    let is_cell = ["Cell", "RefCell", "OnceCell"]
        .iter()
        .any(|cell| last.ident == cell)
        && !last.arguments.is_none();
    is_cell.then_some(&last.ident)
}

/// Whether `ty` is a shared reference to a `dyn BuildContext`.
fn is_build_context(ty: &Type) -> bool {
    let Type::Reference(reference) = bare(ty) else {
        return false;
    };
    let Type::TraitObject(object) = bare(&reference.elem) else {
        return false;
    };
    object.bounds.iter().any(|bound| {
        matches!(bound, TypeParamBound::Trait(bound)
            if bound.path.segments.last().is_some_and(|last| last.ident == "BuildContext"))
    })
}

/// What `ty` borrows from the view: the reference the signature writes, but not
/// a `&'static`, which is a value like any other.
fn borrowed(ty: &Type) -> Option<&TypeReference> {
    match bare(ty) {
        Type::Reference(reference)
            if reference
                .lifetime
                .as_ref()
                .is_none_or(|lifetime| lifetime.ident != "static") =>
        {
            Some(reference)
        }
        _ => None,
    }
}

/// The type a struct holds a parameter of type `ty` as. A build borrows a
/// reference from the view, which holds the value: `&str` is held as a
/// `String`, `&[T]` as a `Vec<T>` and any other `&T` as a `T`.
fn held_type(ty: &Type) -> syn::Result<TokenStream> {
    if let Some(reference) = borrowed(ty) {
        if let Some(mutability) = &reference.mutability {
            return Err(syn::Error::new_spanned(
                mutability,
                "a build changes nothing of its view: take `&T`, or a `Signal<T>` that a callback \
                 writes",
            ));
        }
        if let Some(lifetime) = &reference.lifetime {
            return Err(syn::Error::new_spanned(
                lifetime,
                "a build borrows from the view: write the reference without a lifetime, or a type \
                 that owns its value",
            ));
        }
        return Ok(match bare(&reference.elem) {
            Type::TraitObject(object) => {
                return Err(syn::Error::new_spanned(
                    object,
                    "the view holds what a parameter borrows, and a trait object has no size: \
                     take `&Rc<dyn ..>`",
                ));
            }
            Type::Slice(slice) => {
                let element = &slice.elem;
                quote! { ::std::vec::Vec<#element> }
            }
            Type::Path(path) if path.path.is_ident("str") => quote! { ::std::string::String },
            elem => elem.to_token_stream(),
        });
    }
    if matches!(bare(ty), Type::ImplTrait(_)) {
        return Err(syn::Error::new_spanned(
            ty,
            "a field has one type: name it as a parameter, `fn Name<V: View + Clone>(child: V)`, \
             or take a `BoxedView`",
        ));
    }
    Ok(ty.to_token_stream())
}

/// The view, and its state where it has one.
fn emit(
    function: &ItemFn,
    attributes: &Attributes<'_>,
    parameters: &Parameters<'_>,
    runtime: &syn::Path,
) -> TokenStream {
    let Attributes {
        view,
        levels,
        expected,
    } = attributes;
    let Parameters {
        ctx,
        fields,
        states,
    } = parameters;
    let vis = &function.vis;
    let name = &function.sig.ident;
    let output = &function.sig.output;
    let body = &function.block.stmts;
    let (impl_generics, ty_generics, where_clause) = function.sig.generics.split_for_impl();
    let generics = &function.sig.generics;
    let params = &generics.params;
    let declared = (!params.is_empty()).then(|| quote! { <#params> });

    let held = fields.iter().map(|field| {
        let Field {
            attrs, name, held, ..
        } = field;
        quote! { #(#attrs)* #vis #name: #held }
    });
    let structure = if fields.is_empty() {
        quote! { #vis struct #name #declared #where_clause; }
    } else {
        quote! { #vis struct #name #declared #where_clause { #(#held),* } }
    };

    let (ctx_name, ctx_type) = match ctx {
        Some(argument) => (
            argument.pat.to_token_stream(),
            argument.ty.to_token_stream(),
        ),
        None => (
            local("_ctx").to_token_stream(),
            quote! { &dyn #runtime::BuildContext },
        ),
    };

    if states.is_empty() {
        let this = receiver();
        let bound = fields
            .iter()
            .map(|field| field.bind(&this, is_marked(field)));
        return quote! {
            #[derive(::core::clone::Clone, #runtime::StatelessView)]
            #(#view)*
            #(#levels)*
            #structure

            impl #impl_generics #runtime::StatelessView for #name #ty_generics #where_clause {
                #(#levels)*
                #(#expected)*
                fn build(&self, #ctx_name: #ctx_type) #output {
                    #(#bound)*
                    #(#body)*
                }
            }
        };
    }

    // The state's fields may leave a parameter of the view's out, which a struct may not.
    let types = generics.params.iter().filter_map(|param| match param {
        GenericParam::Type(param) => Some(&param.ident),
        _ => None,
    });
    let marker: Type = parse_quote!(::core::marker::PhantomData<fn() -> (#(#types,)*)>);
    let state_type = format_ident!("__{}State", name.unraw());
    let state_fields = states.iter().map(|State { field, .. }| {
        let Field { name, held, .. } = field;
        quote! { #name: #held }
    });
    let this = receiver();
    let read_once = fields
        .iter()
        .filter(|field| is_read_by(states, field))
        .map(|field| field.bind(&this, true));
    let made = states.iter().map(|State { field, initial }| {
        let Field { name, held, .. } = field;
        quote! { let #name: #held = #initial; }
    });
    let state_names = states.iter().map(|state| state.field.name);

    let given = local("view");
    let given = given.to_token_stream();
    let of_view = fields
        .iter()
        .map(|field| field.bind(&given, is_read_by(states, field) || is_marked(field)));
    let of_state = states
        .iter()
        .map(|State { field, .. }| field.bind(&this, is_read_by(states, field)));

    quote! {
        #[derive(::core::clone::Clone, #runtime::StatefulView)]
        #(#view)*
        #(#levels)*
        #structure

        #(#levels)*
        #[doc(hidden)]
        #vis struct #state_type #declared #where_clause {
            #(#state_fields,)*
            __of: #marker,
        }

        impl #impl_generics #runtime::StatefulView for #name #ty_generics #where_clause {
            type State = #state_type #ty_generics;

            #(#levels)*
            #[allow(unused_variables, reason = "an initial state may need no context")]
            fn create_state(&self, #ctx_name: &dyn #runtime::LifecycleContext) -> Self::State {
                #(#read_once)*
                #(#made)*
                #state_type { #(#state_names,)* __of: ::core::marker::PhantomData }
            }
        }

        impl #impl_generics #runtime::ViewState<#name #ty_generics> for #state_type #ty_generics
        #where_clause
        {
            #(#levels)*
            #(#expected)*
            fn build(
                &self,
                #given: &#name #ty_generics,
                #[allow(unused_variables, reason = "the initial state may be all that reads it")]
                #ctx_name: #ctx_type,
            ) #output {
                #(#of_view)*
                #(#of_state)*
                #(#body)*
            }
        }
    }
}

/// Whether `#[view(..)]` marks the field: the framework reads it, so the body need not.
fn is_marked(field: &Field<'_>) -> bool {
    field.attrs.iter().any(|attr| attr.path().is_ident("view"))
}

/// Whether the expression of a state reads the parameter.
fn is_read_by(states: &[State<'_>], field: &Field<'_>) -> bool {
    states
        .iter()
        .any(|state| names(state.initial.to_token_stream(), field.name))
}

/// Whether `tokens` name `ident`, also in the braces of a format string.
fn names(tokens: TokenStream, ident: &Ident) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(token) => token == *ident,
        proc_macro2::TokenTree::Group(group) => names(group.stream(), ident),
        proc_macro2::TokenTree::Literal(text) => text.to_string().contains(&format!("{{{ident}")),
        proc_macro2::TokenTree::Punct(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refusals::assert_refused;

    #[test]
    fn every_refusal_of_a_component_is_reported_in_one_build() {
        assert_refused(
            expand(
                &quote!(memo),
                quote! {
                    #[inline]
                    async unsafe extern "C" fn Row<'a>(
                        &self,
                        ctx: &dyn BuildContext,
                        (a, b): (u8, u8),
                        text: &'a str,
                        count: &mut u32,
                        child: impl View,
                        #[state] empty: u8,
                        #[state(Cell::new(0))] seen: Cell<u8>,
                        #[cfg(test)] extra: u8,
                        #[state(1)] #[inspect(skip)] mark: u8,
                        painter: &dyn Painter,
                        name: u8,
                        name: u8,
                        #[state(1)] #[state(2)] twice: u8,
                        #[state(1)] #[view(key)] key: u8,
                    ) {}
                },
            ),
            &[
                "takes no arguments",
                "cannot be `async`",
                "cannot be `unsafe`",
                "cannot name an ABI",
                "no lifetime parameter",
                "returns the view it builds",
                "would do nothing",
                "has no `self`",
                "first parameter",
                "has a plain name",
                "without a lifetime",
                "changes nothing of its view",
                "a field has one type",
                "holds the expression that makes the state",
                "take `&Cell<..>`",
                "this attribute would be lost",
                "this attribute would be lost",
                "a trait object has no size",
                "`name` names two parameters",
                "has one `#[state(..)]`",
                "a state is the view's own",
            ],
        );
    }

    #[test]
    fn a_component_is_neither_const_nor_variadic() {
        assert_refused(
            expand(
                &TokenStream::new(),
                quote! { const fn Row(more: ...) -> Text { Text::new("") } },
            ),
            &["cannot be `const`", "cannot be variadic"],
        );
    }

    #[test]
    fn a_component_marks_a_function() {
        assert_refused(
            expand(&TokenStream::new(), quote! { struct Row; }),
            &["marks a function"],
        );
    }
}
