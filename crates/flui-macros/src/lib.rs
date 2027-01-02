//! # FLUI Macros
//!
//! The procedural macros of the FLUI framework. Each is re-exported beside
//! the trait or function it serves, so an author imports it from there and
//! never names this crate:
//!
//! | Macro | Writes | Re-exported as |
//! |-------|--------|----------------|
//! | [`macro@StatelessView`], [`macro@StatefulView`] | `impl View` for a type that implements the authoring trait | `flui_view::StatelessView`, `flui_view::StatefulView` |
//! | [`macro@component`] | a view and its authoring traits from one function | `flui_view::component` |
//! | [`macro@Observable`] | one `FieldOf` per field, `impl Observable` and the accessors of a `Model` | `flui_view::Observable` |
//! | [`macro@Inspect`] | `impl Inspect` for a struct or an enum | `flui_foundation::inspect::Inspect` |
//! | [`macro@MotionValue`] | `impl MotionValue` from each field's vector | `flui_animation::MotionValue` |
//! | [`macro@Lerp`] | a fieldwise `impl Lerp` | `flui_foundation::geometry::Lerp` |
//! | [`macro@Intent`] | `impl Intent`, with the fields marked `#[argument]` open to a caller | `flui_widgets::Intent` |
//! | [`macro@Argument`] | `impl Argument` for an enum of variants without fields | `flui_widgets::arguments::Argument` |
//! | [`macro@Routable`] | `impl Routable` from `#[route("…")]` patterns and `#[nest("…")]` prefixes | `flui_widgets::Routable` |
//! | [`macro@RenderConfig`] | `impl RenderConfig`, the update of a render object from what each field's `#[affects(..)]` says | `flui_rendering::layout::RenderConfig` |
//! | [`macro@main`] | the entry every platform starts an application from | `flui::main` |
//!
//! ## Paths in generated code
//!
//! An expansion names its runtime crate through the consumer's Cargo
//! manifest, under whatever name the manifest gives it. A derive looks for
//! `flui-sdk` first (a package), then the crate that owns the trait (a
//! framework crate), then the `flui` facade (an application). `#[flui::main]`
//! looks for `flui-app`, then the facade: the SDK has no application runtime.
//! A crate with none of them gets a compile error that says which dependency
//! to add.

// Every public item is documented; keep it that way.
#![deny(missing_docs)]
// A macro that prints writes into the compiler's output of every crate that uses it.
#![warn(clippy::print_stdout, clippy::print_stderr)]

mod catalog;
mod component;
mod derive;
mod entry;
mod generics;
mod hygiene;
mod refusals;
mod runtime_path;

use proc_macro::TokenStream;
use syn::{DeriveInput, parse_macro_input};

use derive::view::ViewKind;

/// Emit `impl View` for a type that implements `StatelessView`.
///
/// The author writes the struct and its `impl StatelessView`; the derive
/// writes `View::create_element`, which mounts a stateless element.
///
/// ```rust,ignore
/// use flui_view::prelude::*;
///
/// #[derive(Clone, StatelessView)]
/// struct Greeting { name: String }
///
/// impl StatelessView for Greeting {
///     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
///         // ... return a child View tree ...
///     }
/// }
/// ```
///
/// The type's generic parameters and where clause carry over to the `impl`,
/// which also requires `Self: StatelessView`: a type that derives without
/// implementing the authoring trait is told so at the derive.
///
/// # Inspection
///
/// `#[view(inspect)]` on the type fills `View::inspect` from the type's own
/// `Inspect`, so a view that also derives `Inspect` shows its fields in the
/// element tree's snapshot (ADR-0242 §3):
///
/// ```rust,ignore
/// #[derive(Clone, StatelessView, Inspect)]
/// #[view(inspect)]
/// struct Greeting { name: String }
/// ```
///
/// # Creation sites
///
/// A field of type `CreationSite` marked `#[view(site)]` is the view's
/// creation site (`View::creation_site`). Its `#[track_caller]` constructor
/// fills it with `CreationSite::here()`, and the element copies it at mount.
/// One field of a struct, named or positional, can carry the mark. A `default`
/// that makes the view is `#[track_caller]` too, so `Default` is written by
/// hand: a derived one does not compile beside the field.
///
/// With or without the field, `View::declared_at` answers the line of the
/// derive.
///
/// ```rust,ignore
/// #[derive(Clone, StatelessView)]
/// struct Badge {
///     label: String,
///     #[view(site)]
///     site: CreationSite,
/// }
///
/// impl Badge {
///     #[track_caller]
///     fn new(label: impl Into<String>) -> Self {
///         Self { label: label.into(), site: CreationSite::here() }
///     }
/// }
/// ```
///
/// # Keys
///
/// A field marked `#[view(key)]` is the view's key (`View::key`), by which
/// the parent matches it to the element it had before. The field is a
/// `ViewKey` (`ValueKey<T>`, `UniqueKey`, `GlobalKey<T>`, …), an `Option` of
/// one for a view that is keyed only sometimes, or an `Rc<dyn ViewKey>` or
/// `Box<dyn ViewKey>` for a key whose type the view does not name
/// (`flui_foundation::AsViewKey` lists them). One field of a struct can
/// carry the mark; without it the view has no key.
///
/// ```rust,ignore
/// #[derive(Clone, StatelessView)]
/// struct Row {
///     #[view(key)]
///     key: ValueKey<u64>,
///     label: String,
/// }
/// ```
///
/// # Equal views
///
/// A derived view is not built again when its parent offers a view equal to
/// the one its element holds (`View::should_skip_rebuild`). A view type that
/// is `PartialEq` compares by it (ADR-0412); any other compares field by
/// field (ADR-0448), each field through `ViewValue`, so a row built from
/// data needs no derive beyond the view's own and its record's `ViewValue`:
///
/// ```rust,ignore
/// #[derive(Clone, StatelessView)]
/// struct OrderRow {
///     #[view(key)]
///     key: ValueKey<u32>,
///     order: Rc<Order>,
/// }
/// ```
///
/// An `Rc` or `Arc` field compares by pointer. A field nothing can compare
/// (a callback, a shared cell, a child view) takes every view it is offered.
/// A `PartialEq` that leaves out a field `build` reads keeps a build that
/// would have differed. What a `build` reads besides its view (a signal, an
/// inherited value, state) rebuilds it either way.
///
/// # Refused attributes
///
/// `#[view(...)]` is a compile error wherever the derive could not act on it,
/// and one build reports every such place:
/// `inspect` on a field or given twice, `key` or `site` on the type, on two
/// fields or twice on one, an empty list, any `#[view(...)]` inside an
/// enum or a union, whose values have no field of `self` to read, and one on
/// a generic parameter or inside a field's type. A name spelled as a raw
/// identifier (`#[r#view(r#key)]`) is read as the name.
#[proc_macro_derive(StatelessView, attributes(view))]
pub fn derive_stateless_view(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::view::expand(&input, ViewKind::Stateless)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl View` for a type that implements `StatefulView`.
///
/// The author writes the struct, its `impl StatefulView` and the state's
/// `impl ViewState`; the derive writes `View::create_element`, which mounts a
/// stateful element.
///
/// ```rust,ignore
/// use flui_view::prelude::*;
///
/// #[derive(Clone, StatefulView)]
/// struct Counter { initial: u32 }
///
/// struct CounterState { count: u32 }
///
/// impl StatefulView for Counter {
///     type State = CounterState;
///     fn create_state(&self, _ctx: &dyn LifecycleContext) -> CounterState {
///         CounterState { count: self.initial }
///     }
/// }
///
/// impl ViewState<Counter> for CounterState {
///     fn build(&self, view: &Counter, _ctx: &dyn BuildContext) -> impl IntoView {
///         // ... return a child View tree ...
///     }
/// }
/// ```
///
/// `#[view(inspect)]`, `#[view(key)]`, `#[view(site)]` and their refusals work
/// as they do for [`macro@StatelessView`].
#[proc_macro_derive(StatefulView, attributes(view))]
pub fn derive_stateful_view(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::view::expand(&input, ViewKind::Stateful)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Write a view as one function (ADR-0649).
///
/// The parameters are the view's fields, a parameter marked `#[state(..)]` is its state, and the
/// body is its `build`:
///
/// ```rust,ignore
/// use flui::prelude::*;
///
/// /// Counts from `start`.
/// #[component]
/// fn Counter(
///     ctx: &dyn BuildContext,
///     start: u32,
///     #[state(ctx.signal(start))] count: Signal<u32>,
/// ) -> impl IntoView {
///     RawButton::new(Text::new(format!("Pressed {} times", count.get(ctx))))
///         .on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
/// }
///
/// let view = Counter { start: 3 };
/// ```
///
/// It expands to the struct, its derive and the `impl StatelessView` or `impl StatefulView` with
/// its `ViewState` that an author would write by hand. A state that needs more of its life than
/// its creation (`did_update_view`, `dispose`) is written with the traits.
///
/// # Parameters
///
/// The body sees each parameter at the type the signature gives it. A value is a clone made for
/// the build, which for a `Signal`, a number or an `Rc` costs nothing to speak of. A reference is
/// borrowed from the view, which holds the value: `&T` is a field of type `T`, `&str` a `String`
/// and `&[T]` a `Vec<T>`. A `&'static T` is a value. What the body writes into a value is gone with
/// the build, so a `Cell` is taken by reference and refused by value.
///
/// `ctx: &dyn BuildContext` comes first, and may be left out where neither the body nor a state reads
/// it. A field's visibility is the
/// function's.
///
/// # State
///
/// `#[state(expression)]` makes the value once, when the element mounts. The expression reads the
/// view's parameters, the states before it and `ctx`, which is the `LifecycleContext` of
/// `StatefulView::create_state` there. The state stays for the element's life, whatever the parent
/// gives the parameters later. A handle made in the body instead (`TextEditingController::new()`) is
/// a new one in every build. Under `flui run` an edit of the expression restarts the application, so
/// the new value is seen; an edit of the body keeps the state.
///
/// # Attributes
///
/// `#[view(key)]` marks a parameter as it marks a field of [`macro@StatelessView`]. Documentation,
/// `#[derive(..)]` and `#[view(inspect)]` or `#[view(always_rebuild)]`, written below
/// `#[component]`, go to the struct, and a derive's own attribute on a parameter to its field. A
/// lint level holds for the structs and the code, an `#[expect(..)]` for the body. A `#[cfg(..)]`
/// stands above `#[component]`; any other attribute is refused.
#[proc_macro_attribute]
pub fn component(args: TokenStream, item: TokenStream) -> TokenStream {
    component::expand(&args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive `Observable` (`flui_view`) for a model's struct: one
/// `const FIELD_<NAME>: &'static FieldOf<Self, T>` per field, `impl Observable`, and a trait
/// `<Type>Fields` implemented for `Model<Type>` with one accessor per field (ADR-0549 §2).
///
/// The type is a struct with named fields and no generic parameters, and the constants are
/// named after the fields (`r#type` gives `FIELD_TYPE`). Every field must be `PartialEq`,
/// which the generated comparison reports at the field, unless it carries
/// `#[observable(uncompared)]`, which counts it as changed in every comparison. A 65th field
/// is refused, since a field set carries 64 bits. A field less visible than its struct, or
/// named as a method `Model` already has, has its constant alone.
///
/// ```rust,ignore
/// #[derive(Default, Observable)]
/// struct Form { name: String, email: String, agree: bool }
///
/// // A read of one field depends on that field:
/// let ready = form.read(ctx, |form| !form.get(Form::FIELD_NAME).is_empty());
/// // `FormFields` gives the fields of a `Model<Form>` by name:
/// let name: ReadSignal<String> = form.name().into();
/// ```
#[proc_macro_derive(Observable, attributes(observable))]
pub fn derive_observable(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::observable::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl Inspect` (`flui_foundation::inspect`) for a struct or an enum (ADR-0242 §4).
///
/// Re-exported as `flui_foundation::inspect::Inspect`, beside the trait, which documents the
/// field attributes. `#[inspect(...)]` describes a field: on the type, on a variant, on a generic
/// parameter or inside a field's type, with an empty list or with one attribute given twice, it
/// is a compile error, and one build reports every one. A name or an identifier value spelled as
/// a raw identifier (`r#skip`, `level = r#debug`) is read as the name.
///
/// A field whose type has no value mapping is a compile error naming the ways out (`skip`,
/// `with`, `debug`, or a `ToValue` impl); a union is refused, because which of its fields is
/// live is unknown.
#[proc_macro_derive(Inspect, attributes(inspect))]
pub fn derive_inspect(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::inspect::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl MotionValue` for a nonempty struct, so the type can be
/// spring-animated by `flui_animation::AnimatedValue`.
///
/// Each field must implement `MotionValue`, with a concrete vector width.
/// Nested values are flattened in declaration order, with their rest
/// distances. A field whose written type is `f64` states its unit with one
/// helper attribute: `#[motion(length)]` for a length in logical pixels, which
/// rests within half a device pixel of the presentation the value moves on,
/// or `#[motion(fraction)]` for a value in its own units, which rests within
/// `0.001`. A missing, unknown or doubled key, or a key on a field of another
/// type, is refused naming the field. The derive reads the written type, so an
/// alias of `f64`, or a type written as a macro, takes `f64`'s `0.001` unmarked.
/// A width that depends on a
/// type, const or lifetime parameter cannot be summed in an array length on
/// stable Rust, so such a type is refused. The struct must be `Clone`.
/// Interpolation, for a tween or a keyframe track, is [`macro@Lerp`]'s.
///
/// # Example
///
/// ```rust,ignore
/// use flui_animation::MotionValue;
/// use flui_foundation::geometry::{Lerp, Offset};
///
/// #[derive(Clone, Lerp, MotionValue)]
/// struct Card {
///     position: Offset<f64>,
///     #[motion(length)]
///     width: f64,
///     #[motion(fraction)]
///     opacity: f64,
/// }
/// ```
#[proc_macro_derive(MotionValue, attributes(motion))]
pub fn derive_motion_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::motion_value::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit a fieldwise `impl Lerp` for a struct: each field interpolates by its
/// own `Lerp`, and `t` of exactly 0 or 1 returns a clone of that endpoint.
///
/// A field whose type names a type parameter bounds the impl by
/// `FieldType: Lerp`. The struct must be `Clone`.
///
/// # Example
///
/// ```rust,ignore
/// use flui_foundation::geometry::Lerp;
///
/// #[derive(Clone, Lerp)]
/// struct Shadow {
///     offset: flui_foundation::geometry::Offset<f64>,
///     blur: f64,
/// }
/// ```
#[proc_macro_derive(Lerp)]
pub fn derive_lerp(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::lerp::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl ViewValue` for a struct or an enum: two values are the same when every field is
/// (for an enum, the same variant with the same fields), each compared by its own `ViewValue`.
///
/// A field whose type is not a `ViewValue` (a `RefCell`, a `Cell`, a lock, a closure) fails to
/// compile at that field: a view that holds the type then skips an equal rebuild only by what
/// the type itself compares (ADR-0448). A field whose type names a type parameter bounds the impl
/// by `FieldType: ViewValue`.
///
/// # Example
///
/// ```rust,ignore
/// use flui_view::ViewValue;
///
/// #[derive(Clone, ViewValue)]
/// struct Order {
///     number: u32,
///     customer: String,
/// }
/// ```
#[proc_macro_derive(ViewValue)]
pub fn derive_view_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::view_value::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl Intent`, with the fields marked `#[argument]` open to a caller that gives them other values
/// (ADR-0526 §1).
///
/// ```rust,ignore
/// use flui_widgets::Intent;
///
/// #[derive(Clone, Intent)]
/// struct AddToBasket {
///     product: ProductId,
///     in_stock: u32,
///     /// How many of them.
///     #[argument(least = 1, most = self.in_stock)]
///     count: u32,
///     /// The day it is wanted.
///     #[argument(parse, like = "2027-01-31", least = self.today())]
///     day: Option<Date>,
/// }
/// ```
///
/// A field without the mark is the application's: the button of the apples adds apples, whoever asks. The
/// name, the doc comment and the present value of an open field are what an agent reads of it.
///
/// - `least` and `most` bound a number by its own type and a text (`String`) by its characters, both ends
///   included.
/// - `one_of` lists the values there are, in an array, a slice or a `Vec`: of the type of the field, of `T`
///   where that is `Option<T>`, and `&str` or `String` for a text. A field of a type parameter needs
///   `T: Argument<Choice = T>` for it.
/// - `parse` opens a field of a type that is no `Argument`, or `Option<T>` of one, through its `Display` and
///   `FromStr`; `like` is one text it reads, which the caller is shown. Its bounds are compared by its
///   `PartialOrd` and may be borrowed, its choices by its `PartialEq`; one whose text does not read as that
///   choice is left out of the list.
///
/// The bounds are expressions over `self`, computed when the operation is offered and again on the copy a
/// call has made, so `least = self.from` holds for a `from` of the same call. The type must be `Clone`
/// where a field is open.
///
/// Rejected at compile time: a mark on anything but a named field of a struct, an unknown, doubled or empty
/// entry, `parse` with neither `like` nor `one_of`, `like` without `parse`, `one_of` beside a bound, an
/// open field whose type is no `Argument`, and a bound of a type whose values have no order.
#[proc_macro_derive(Intent, attributes(argument))]
pub fn derive_intent(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::intent::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl Argument` for an enum of variants without fields: a call names one of them (ADR-0526 §1).
///
/// The names are those `#[derive(Inspect)]` shows, which the type derives beside it.
///
/// ```rust,ignore
/// #[derive(Clone, Copy, Inspect, Argument)]
/// enum Size {
///     Small,
///     Large,
/// }
/// ```
#[proc_macro_derive(Argument)]
pub fn derive_argument(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::argument::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl RenderConfig` for the struct a render object is configured with (ADR-0521 §6).
///
/// Each field states what a change of it marks, by one entry of `#[affects(..)]`: `none`,
/// `layout`, `paint`, `layer` or `semantics`, or `by = path` for a
/// `fn(&Old, &New) -> RenderUpdateImpact` that both values decide. The trait documents them.
///
/// ```rust,ignore
/// use flui_rendering::layout::RenderConfig;
///
/// #[derive(RenderConfig)]
/// struct RenderBadge {
///     #[affects(paint)]
///     color: Color,
///     #[affects(semantics)]
///     label: String,
///     #[affects(by = Outline::change)]
///     outline: Outline,
/// }
/// ```
///
/// `#[remembers(Phase)]` on the struct names the type a node of it remembers between frames.
/// `#[keeps(Rows)]` names the type a layout of it leaves for its hooks.
///
/// A field is compared by its `PartialEq`, except by `by`. A field whose type names a type
/// parameter bounds the impl by `FieldType: PartialEq`.
///
/// Rejected at compile time, all in one build: a field without the attribute, with an unknown,
/// empty or second entry; a field whose type names a cell or a lock (`Cell`, `RefCell`, `Mutex`,
/// an atomic), whose writes would mark nothing; `affects` anywhere but on a field, `remembers` or `keeps`
/// anywhere but on the struct, or twice; an enum or a union. The derive reads the written type: a cell
/// inside another type, or behind an alias, is not seen.
#[proc_macro_derive(RenderConfig, attributes(affects, remembers, keeps))]
pub fn derive_render_config(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::render_config::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Emit `impl Routable` for a route enum: `to_path` and `from_path` from one
/// `#[route("…")]` pattern or one `#[nest("…")]` prefix per variant
/// (ADR-0330 §1, ADR-0443 §1).
///
/// ```rust,ignore
/// use flui_widgets::prelude::*;
///
/// #[derive(Routable, Clone, PartialEq)]
/// enum AppRoute {
///     #[route("/")]
///     Home,
///     #[route("/note/:id")]
///     Note { id: u32 },
///     #[nest("/settings")]
///     Settings(Nested<SettingsRoute>),
///     #[nest("/org/:org")]
///     Org { org: u32, route: Nested<OrgRoute> },
/// }
/// ```
///
/// A `#[nest]` variant holds exactly one `Nested<C>` field, `C` a route type
/// whose locations sit below the prefix, and an `Eq` field per prefix parameter.
/// The field is found by the last segment of its type, `Nested<…>`, since a
/// macro sees spellings and not types: a type of the application's own named
/// `Nested` reads as one. `to_path` prints the prefix and joins the child's
/// path, so a child at `/` prints the prefix alone; the query is the child's.
/// `from_path` hands the rest of a location under the prefix, with its query,
/// to `C`, read in place. `From<C>` builds a `#[nest]` variant with no prefix
/// parameter when no other `#[nest]` variant holds a child type of the same
/// name, the last path segment with its arguments: `SettingsRoute` and
/// `crate::SettingsRoute` are one name, and neither variant gets `From`. Two
/// names of one type, through an alias, give two `From` impls of it, which
/// rustc refuses at the second field; spell both the same way. A `#[nest]`
/// variant takes no `#[query]` on any field, the child's included, and only
/// `branches` after the prefix, not `returns`: it has no page of its own. Its
/// prefix has no trailing `/` unless it is `/`.
///
/// `#[nest("/", branches)]` keeps a stack for each variant of the child type
/// (ADR-0443 §4), which then has `#[nest]` variants alone: the tabs of an
/// application, say. A navigation to a location of another one keeps the
/// stack it leaves, and one to that variant's own root brings back the stack
/// it was left with.
///
/// `#[route("/colour", returns = Colour)]` declares the type of the value the
/// page returns to whoever pushed it with `push_for_result`; without it the
/// page returns `()`. `result_type` answers it, a `#[nest]` variant with its
/// child's. `#[route("/login", root)]` marks a route as a stack root so
/// `back_stack` opens it alone without synthesizing ancestor prefix pages
/// beneath it.
///
/// A `#[route]` variant may also carry one or more `#[redirect("/old/:id")]`
/// alias patterns that parse to the same variant while `to_path` still prints
/// the canonical `#[route]` path.
///
/// A pattern starts with `/` (`/` alone is the root) and has no empty
/// segment, no trailing `/`, and no `?`, `#` or `%`. A `:name` segment fills
/// the field `name` (`:type` fills `r#type`), which prints through `Display`
/// and parses through `FromStr`; a trailing `:..name` catch-all segment fills
/// a `Vec<T>` field with zero or more remaining segments; every other segment
/// is literal text, encoded
/// by `RoutePath`. Every field appears as exactly one parameter, except a
/// field marked `#[query]`, which is read from the location's query by its
/// name (`#[query(rename = "k")]` names another key): `Option<T>` is `None`
/// without the key, `Vec<T>` takes every value of the key, and any other
/// `T: Default` is its default without it. `to_path` prints the query
/// fields in declaration order and leaves out `None` and an empty `Vec`.
///
/// Rejected at compile time: a struct, union or generic type; a type without
/// a variant; a tuple variant that is not `#[nest]`; `#[route]`, `#[nest]`
/// or `#[redirect]` on the type or on a field, `#[query]` on the type or on a
/// variant, `#[redirect]` on a `#[nest]` variant, and any of them inside a
/// field's type; a variant with no `#[route]`, two, both `#[route]` and
/// `#[nest]`, or one with anything but `root` or `returns = Type` after the
/// pattern; a
/// `#[nest]` variant without exactly one `Nested<_>` field, with `#[query]` on
/// a field or anything but `branches` after the prefix, whose prefix ends in
/// `/`, contains `:..name`, or with `branches` over a child that has a
/// `#[route]` variant; a non-final `:..name` catch-all or one bound to a
/// non-`Vec<_>` field; a
/// `Nested<_>` field in a `#[route]` variant; a `Nested<C>` whose `C` is not
/// `Routable`, reported on the field; a malformed pattern; a parameter that
/// names no field, or a
/// field no parameter names, a parameter that names a `#[query]` field, a
/// malformed, empty or doubled `#[query(...)]`, a key renamed twice, two
/// fields of a variant that read one query key; two patterns of the same
/// shape, since the second could never be parsed, and two prefixes of the
/// same shape. Everything the type, its variants and their fields get wrong
/// is reported in one build.
///
/// `from_path` tries exact patterns from the most specific: a literal segment
/// wins over a parameter in the same place whatever the declaration order,
/// so `/s/new` parses as the `/s/new` variant even beside `/s/:slug`. Then it
/// tries the prefixes, more segments first and a literal above a parameter;
/// a child that matches nothing lets the next prefix try. Trailing `:..name`
/// catch-all patterns are tried last, longest fixed prefix first. A path no pattern
/// matches is `RouteParseError::NoMatch`; a path whose pattern matches but
/// whose segment does not parse as its field is `RouteParseError::Param`,
/// the first such failure, a child's included, naming the whole location.
#[proc_macro_derive(Routable, attributes(route, query, nest, redirect))]
pub fn derive_routable(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    derive::routable::expand(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Mark the function an application starts from, so that one entry runs on
/// every platform, as Flutter's `main` does.
///
/// ```rust,ignore
/// // src/lib.rs
/// #[flui::main]
/// pub fn run() -> Result<(), flui::LaunchError> {
///     flui::run_app(Counter)
/// }
///
/// // src/main.rs: the desktop, iOS and the web start here
/// fn main() -> Result<(), flui::LaunchError> {
///     counter::run()
/// }
/// ```
///
/// The desktop, iOS and the web start
/// from the binary's `fn main`, which calls it. On Android, whose system
/// loads the library as a `cdylib` and calls an exported `android_main`
/// with its `AndroidApp`, the attribute writes that `android_main`: it hands
/// the `AndroidApp` to the run the function starts and logs the function's
/// `Err`. So an application writes no Android code.
///
/// The function starts by recording the URL schemes and web domains the
/// crate's `[package.metadata.flui.declares]` lists (`url-schemes`,
/// `associated-domains`, a feature's while the crate is compiled with it),
/// read as the crate compiles: the run the function starts opens those, the
/// ones `flui build` registers with the operating system, unless the
/// application gives `Application::declares`.
///
/// The function takes nothing and returns `()` or `Result<(), E>` with a
/// displayable `E`; an `async`, `unsafe`, generic or argument-taking
/// function is a compile error on every target, each such part of the
/// signature reported in one build, and so are arguments on the attribute.
#[proc_macro_attribute]
pub fn main(args: TokenStream, item: TokenStream) -> TokenStream {
    entry::expand(args.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Compile a directory of MessageFormat 2 sources into a message catalog
/// (ADR-0550): a type whose items name the messages, and a pack of typed
/// tables for each locale file.
///
/// ```rust,ignore
/// // src/messages.rs, with `l10n/en.toml` and `l10n/de.toml` beside `src/`
/// flui::catalog!(pub AppMessages, "../l10n", source = "en");
///
/// let title = AppMessages::TITLE.resolve(ctx);
/// let place = AppMessages::tab_position(2, 4).resolve(ctx);
/// ```
///
/// The directory is named relative to the file that writes the path, as
/// `include_bytes!` names a file. Each `*.toml` in it is the file of the
/// locale its name spells (`de-AT.toml`): a table `[messages]` whose values
/// are messages of the profile ADR-0550 §1 states, and in a translation an
/// `inherits` naming a file of its language and a `pending` list of messages
/// read from the source until translated. A translation that lacks a
/// message, names another argument or leaves out a plural category its
/// language has does not compile; the error names the file, the key and the
/// locale.
///
/// A message without arguments is an associated `const`; one with arguments
/// is a function whose parameters are the message's `.input` declarations in
/// order (one variable may be annotated where it stands), an `:integer` as
/// `impl Into<Integer>` and a string as `&str`.
///
/// The packs linked are those of the languages the build declares
/// (`FLUI_APP_LANGUAGES`, which `flui` writes from `[app] languages`), the
/// source's always, and every pack where none is declared.
/// `languages = "en,de"` states that declaration in place of the build's:
/// it is the seam a test's fixture catalog uses, so that a test can hold a
/// catalog whose build left a language out, and nothing else writes it.
#[proc_macro]
pub fn catalog(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as catalog::CatalogInput);
    catalog::catalog(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// A pack of a catalog's messages an application binds
/// (`message_packs`), from one file (ADR-0550 §7):
///
/// ```rust,ignore
/// const RU: Pack<WidgetsMessages> =
///     pack!(flui::widgets::WidgetsMessages, "ru", "l10n/flui-widgets.ru.toml");
/// ```
///
/// The file is named relative to the file that writes the path and holds
/// the table `[messages]` alone, any subset of the catalog's messages,
/// checked against the catalog as a catalog's files are.
/// `pack!(…, complete)` also refuses a file that lacks a message.
#[proc_macro]
pub fn pack(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as catalog::PackInput);
    catalog::pack(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// The callback a catalog's exported macro hands its shape to, with the
/// arguments of `pack!`. `flui-widgets` re-exports it hidden; nothing else
/// names it.
#[doc(hidden)]
#[proc_macro]
pub fn pack_tables(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as catalog::PackTablesInput);
    catalog::pack_tables(input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
