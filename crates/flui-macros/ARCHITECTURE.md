# FLUI macro architecture

The proc-macro crate owns derive expansion. Runtime traits remain in their
owning crates; generated code resolves them from the consuming manifest.

## Mapping decisions

### Compose fixed-width animation fields

`MotionValue` derives flatten each field's associated `AnimationVector`
in declaration order. `AnimationVector::COMPONENTS` is the width of its sealed
scalar array; no type names, memory layout assumptions or heap buffers determine
the representation. `#[derive(Lerp)]`, a separate derive, delegates to each field, preserving geometry
extrapolation and premultiplied color interpolation, and returns exact authored
endpoints. The shared scalar `Lerp` handles representable extreme differences.
The derive also concatenates `rest_distances` in that same field order, each
`RestDistance` keeping the unit its field's converter states
([ADR-0415](../../docs/adr/ADR-0415-motion-rests-within-half-a-device-pixel.md) §2).
Distances are not converted through `to_vector`: a nonlinear value converter
need not preserve distances. An `f64` cannot tell a length from a fraction, so a
field whose written type is `f64` names its unit with one helper attribute:
`#[motion(length)]` writes `DevicePixels(REST_DEVICE_PIXELS)`, and
`#[motion(fraction)]` takes `f64`'s own `Units(0.001)`. A missing key, an unknown
key, both keys, or a key on a field of another type is refused naming the field,
and `#[motion]` on the type or elsewhere in the item is refused where it stands.
The derive reads the written type: `f64`, `core::primitive::f64` and
`std::primitive::f64` need the attribute, while an alias of `f64` is a path it
cannot resolve, and a type written as a macro (`my_f64!()`) is tokens it does not expand: each
takes `f64`'s distance unmarked. `nested_springs_keep_each_fields_rest_units` in
`flui-animation`'s `tests/derive_motion_value.rs` observes nested geometry retaining its own
completion timing rather than adopting the scalar field's distance.

Empty structs are refused because they have no motion components. A field that
references a type or const parameter is refused at its type: stable Rust
cannot sum generic-dependent associated widths into an array length. A type with
a lifetime parameter is refused at the parameter, since an array length names no
lifetime. Unused const parameters with concrete fields remain supported. A manual
implementation can choose a concrete vector representation when a generic author
needs one.

`tests/derive_motion_value.rs` in `flui-animation` tests named, tuple and
nested fields, color behavior and actual registered retargeting.
`trybuild_ui::ui_tests` in `flui-sdk` tests SDK expansion, aliases, concrete const
generics, empty structs, missing field traits and generic-dependent widths.
`external_consumers_extend_and_test_through_the_facade` runs a mounted custom
painter in external projects with both ordinary and renamed facade dependencies.
Its `nested_custom_motion_repaints_and_retargets_through_the_facade` case reads
the submitted rectangle's geometry and color, preserves its velocity at a
retarget seam, and asserts that the card does not rebuild on moving frames.

### Resolve runtime paths through Cargo dependencies

All the derives use `proc-macro-crate` to resolve names in the consumer's
manifest, in this order:

1. `flui-sdk`, giving `::flui_sdk::{view,foundation,animation,rendering,widgets}`: a
   package builds on the SDK alone (ADR-0088 §4).
2. The owning crate (`flui-view`, `flui-foundation`, `flui-animation`,
   `flui-rendering`, `flui-widgets` for `Routable`), so framework crates and advanced consumers
   keep their explicit owner/version selection.
3. The `flui` facade, whose runtime modules serve an application.

Every step honors Cargo renames without per-derive configuration attributes.
`#[flui::main]` skips the first step and looks up `flui-app`, then the facade:
a package has no entry function, so the SDK does not re-export the application
runtime.

The SDK comes first because `proc-macro-crate` reads `[dependencies]` and
`[dev-dependencies]` alike: a package with the facade or an internal crate as a
dev-dependency (for its tests or examples) would otherwise expand to a crate its
library build does not link. The one shape this order cannot serve is an owner
as a normal dependency beside `flui-sdk` as a dev-dependency only; no crate has
it, and such a crate should name the owner through the SDK instead.

When Cargo reports the consuming package itself, expansions use its absolute
crate name. Runtime libraries provide a private `extern crate self` alias;
the same generated path also works in the package's separate integration-test
targets. Using `crate::` would refer to those test crates instead of the library.

The resolver follows [proc-macro-crate 3.5.0](https://docs.rs/proc-macro-crate/3.5.0/proc_macro_crate/)
and [Cargo dependency renaming](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#renaming-dependencies-in-cargotoml).
Owner unit tests cover expansion inside libraries; the consumer integration test
`external_consumers_extend_and_test_through_the_facade` (`tests/facade_consumer.rs` at the root)
covers facade-only and renamed-facade manifests. SDK-only manifests and the SDK beside a facade
dev-dependency are **Unasserted:** no test pins this.

### An attribute that would do nothing is a compile error

A derive registers its helper attribute (`view`, `inspect`, `affects`, `route`, `redirect`, `nest`, `query`)
for the whole item, so rustc accepts it anywhere inside. A derive reads the
attributes of three places: the type, its variants and their fields. Reading
its input into a typed description, before it looks up a runtime path, it
refuses there each attribute it could not act on:

- one in a place that takes none: `#[affects(...)]` off a field, `#[view(...)]` on an enum's variant or field
  or a union's field, `#[inspect(...)]` on a type or a variant, `#[route]`, `#[redirect]` or `#[nest]` on
  the type or a field, `#[redirect]` on a `#[nest]` variant, `#[query]` on the type, a variant or a field of a `#[nest]`
  variant;
- one repeated where a single one takes effect: `#[view(inspect)]` twice, `key`
  or `site` twice on a field or on two fields, one `inspect` key twice on a
  field, a second `#[route]` or `#[nest]` on a variant or `#[query]` on a field, `rename`
  twice;
- a list without an entry: `#[view()]`, `#[inspect()]`, `#[affects()]`, `#[query()]`.

Everywhere else in the item that syn parses (a generic parameter, a parameter
of a function pointer in a field's type, an expression or an item inside a
discriminant) `derive::attribute::refuse_unread` refuses the helper: no derive
reads it there, and the generated `impl` would repeat a generic parameter's
attribute outside the helper's scope
(`a_helper_outside_the_type_its_variants_and_their_fields_is_refused`). The
tokens of a macro call inside the item are not parsed, so a helper written
among them is not seen.

Accepting any of these would leave the author with a view that reports no
creation site, a field that reports under a name they did not expect, or a
route whose query never parses, and no diagnostic.

rustc resolves a helper written as a raw identifier (`#[r#view(site)]`) to the
same helper. The derives therefore compare every name without its `r#`: a
helper and an entry of its list through `derive::attribute::is_named`, an
identifier taken as a value (`level = r#debug`), and a generic parameter named
in a field's type (`generics::mentions_param`). A comparison of the identifier
as written would pass a raw helper by every refusal above and refuse a raw
entry the author meant (`an_entry_reads_the_same_spelled_raw`,
`an_entry_and_its_value_read_the_same_spelled_raw`,
`a_query_field_reads_its_own_name_or_the_one_it_is_renamed_to`).

### A macro reports every refusal of its input at once

An author shown one refusal a build fixes it, builds again and meets the next.
Each derive, and `#[flui::main]` for the signature of its function, records
what it refuses in `refusals::Refusals`. The only way to a record is
`Refusals::collect`, which runs the reading and answers with its value or with
every refusal recorded, so a refusal that was recorded cannot be left
unreported (`a_collection_is_its_value_or_every_refusal_in_the_order_found`).

Two things end a reading early. A shape the macro does not take (a union, a
struct where `Routable` takes an enum, a tuple struct where `Observable`
takes named fields) leaves no variants or fields to read; what was recorded
before it is reported with it. An attribute that is not a list of entries
(`#[inspect = "x"]`, a literal or nothing where an entry's name goes:
`#[inspect(1)]`, `#[inspect(skip,, debug)]`) has no next entry to read on
from; the item's other lists are still read. A refused entry does not end its
list: `derive::attribute::parse_entries` records it and steps over the rest of
it. A value written `= expression` is read again from where it starts, so that a
comma between generic arguments (`HashMap::<u8, u8>::new()`) stays inside it
and a reader that stopped inside the value (`level = Foo::<A, B>::X`) does not
leave its tail to be read as entries; what follows an entry without `=` is
stepped over a token at a time. That holds whether the derive does not know
the entry, refuses its value, was given it twice or finds tokens after it that
it does not take (`skip = 1`). The checks of what a field's entries combine to
(`skip` with another entry, `debug` with `with` or `default`) read which
entries were written, so a refused value does not hide them; a `#[query]`
with anything refused has no key the derive could compare with the other
fields' keys. `Routable` reads on past a variant it
refuses: a variant whose pattern reads is compared with the patterns after it
whatever its fields got wrong, and a field whose `#[query]` is refused still
counts as a query field, so it is not also reported as missing from the
pattern.

One test per macro counts the refusals of an input that earns several:
`every_refusal_of_a_views_attributes_is_reported_in_one_build`,
`every_refusal_of_a_described_type_is_reported_in_one_build`,
`every_refusal_of_a_route_type_is_reported_in_one_build`,
`every_refusal_of_a_converted_type_is_reported_in_one_build`,
`every_refusal_of_a_providers_data_is_reported_in_one_build`,
`every_refusal_of_a_configuration_is_reported_in_one_build`,
`every_refusal_of_an_entry_signature_is_reported_in_one_build`.

Because the refusals precede the manifest lookup they are unit tests of `expand`
in this crate (`a_misplaced_view_attribute_is_refused_with_its_place`,
`an_inspect_attribute_that_would_do_nothing_is_refused`,
`a_route_or_query_attribute_out_of_place_is_refused`); the trybuild cases
`view_attribute_placement` in `flui-view`, `inspect_unsupported_shape` in
`flui-sdk`, `misplaced_attributes` and `generic_enum` in `flui-widgets` and
`main_attribute_refuses_generics` at the root pin what the author sees: the
message and what it underlines. An attribute out of place or empty is
underlined whole, and an item that is generic at its parameter list or, with a
`where` clause alone, at the keyword (`generics::declared`): a clause may have
no predicate, and then prints as nothing a span could cover.

### A name the expansion declares resolves at the macro

An expansion declares parameters, locals and pattern bindings beside tokens
its author wrote: `#[inspect(default = EXPR)]` and `#[inspect(with = path)]`
paste an expression into the generated `inspect`. Every such name comes from
`hygiene::local` (a block's label from `hygiene::label`), spanned
`Span::mixed_site()`, the hygiene of a `macro_rules!` local: the author's
expression cannot name the derive's `out`, and a function of the author's
called `out` is what `with = out` means
(`an_attributes_expression_names_the_authors_items_not_the_derives_locals` in
`flui-foundation`). The names stay plain, so rustdoc shows
`fn inspect(&self, out: &mut Fields<'_>)` on a derived impl. The limit is the
one `macro_rules!` has: an item is not a local, so a constant or a unit struct
of the author's with a local's lower-case name still meets it in a pattern.

Such a name is a different span from the author's tokens around it, and rustc
reports one failure once per span. Code spanned at a field's type therefore
names what depends on that type through the type alone, never through a local
of the expansion: `MotionValue` writes each field's part of the vector as
one expression over `<FieldType as MotionValue>`, so a field that is not a
converter is reported once, at the field (`non_motion_field` in `flui-sdk`).
The field of an enum's variant has to be read through a binding the derive
declares, so `Inspect` reports its unmapped type at the derive and labels the
field (`inspect_unmapped_field`).

`self` is hygienic too. Written inside code spanned at a field or its type it
takes that token's context, and where the field comes from a `macro_rules!`
the derive does not, it no longer names the generated signature's `&self`
(E0424). Such code interpolates `hygiene::receiver`, a `self` of the call
site's context (`a_derive_reads_fields_a_macro_rules_caller_wrote` in
`flui-view`, `a_type_from_a_macro_round_trips_and_lerps` in `flui-animation`'s
`tests/derive_motion_value.rs`).

### A view's key is a field

`#[view(key)]` writes `View::key` from the marked field through
`flui_foundation::AsViewKey`, so the field keeps the type the view needs:
a key, an `Option` of one, an `Rc<dyn ViewKey>` or a `Box<dyn ViewKey>`. The
derive names no key type. A field that holds no key fails at the field's type
with the trait's `on_unimplemented` note (trybuild `view_key_field_is_not_a_key`
in `flui-view`), and a field type that names one of the view's parameters adds
`FieldType: AsViewKey` to the impl, so the view is a `View` for the parameters
that make the field a key. A view with a key therefore derives like any other
(`a_derived_view_reports_the_key_its_marked_field_holds`); an `impl View`
written by hand is for a view that mounts its own element or overrides
`can_update`, or writes a `should_skip_rebuild` of its own.

### A derived view compares itself, whole or field by field

Both view derives write `View::should_skip_rebuild` as method lookups the compiler resolves at
the derive's type, so `View` carries no `PartialEq` bound. `flui_view::__equal::Pair` answers
first: `ByPartialEq` gives `Some` for a type that is `PartialEq`
([ADR-0412](../../docs/adr/ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md)),
`Uncompared` gives `None` for any other. On `None` a struct's fields are compared one by one
through `__equal::Field`: `ByViewValue` for a field that is `ViewValue`, `Opaque` (`None`, take
the rebuild) for any other, a `Copy + PartialEq` type included, since `&Cell<T>` is one
([ADR-0448](../../docs/adr/ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md)).
An enum or union view without `PartialEq` takes the rebuild. `#[derive(ViewValue)]` writes the
trait for a struct or enum whose every field is `ViewValue`, and refuses a union.
Beside it the derives write `View::uncompared`, for a measurement of the builds (ADR-0448 §4): the
name of the first field that is `Opaque`, or `enum` or `always_rebuild` where the type itself is not
compared.
`#[view(always_rebuild)]` on the type writes no comparison, for a view whose fields do not
show everything its `build` reads
(`a_derived_view_skips_an_equal_rebuild_by_its_partial_eq`,
`a_derived_view_without_partial_eq_compares_field_by_field`,
`a_field_nothing_can_compare_takes_the_rebuild`,
`a_view_marked_always_rebuild_is_taken_though_it_compares_equal` in `flui-view`).

### Inspect derive: the field type is the mapping

`#[derive(Inspect)]` (ADR-0242 §4) writes one `Fields` call per field and leaves the value
mapping to the runtime's `FieldValue`/`ToValue` traits instead of matching type names, so a
type alias, a re-export or a user's own `ToValue` impl all work, and an unmapped type fails at
the derive through the trait's `#[diagnostic::on_unimplemented]` hint (`skip`, `with`, `debug`,
or an impl). Where-bounds are added only for fields that mention a type parameter; a concrete
field is checked at its call. The kind is the identifier (`r#` stripped), with no
`type_name` scanning; a generic type adds `kind_args`, one `core::any::type_name` per type
parameter. A fieldless enum also gets `ToValue` (a `Value::Variant`), which is what lets it be
another type's field. A union is refused: which field is live is unknown. The diagnostics are
pinned by `inspect_unmapped_field` and `inspect_unsupported_shape` in
`crates/flui-sdk/tests/compiler_guards.rs`; behaviour by `the_derive_describes_every_shape_with_its_attributes`
in `flui-foundation`.

### RenderConfig derive: a field cannot leave out what it marks

`#[derive(RenderConfig)]` (ADR-0521 §6) refuses a field without `#[affects(..)]`: a setter that
forgets its mark shows as a stale frame, and an attribute left out shows at the build. It is the one
way the trait is implemented, so the fields and their marks stand in one place. A field that is a
configuration itself is a `part`, which goes on to its own `update`; one in an `Option` is refused until
it says what its arrival and departure mark (`a_part_that_may_be_absent_says_what_its_presence_marks`).

It also refuses a field whose type names a cell, a lock or an atomic, since a write through one
changes the configuration with nothing marked. The check reads the type as written, inside a generic
argument too, and does not see through an alias or into a struct of the author's; the argument of a
function type holds nothing and is not read (`a_field_whose_type_names_a_cell_is_refused`,
`a_type_that_only_sounds_like_a_cell_is_not_refused`).

A changed field is swapped, not assigned, so its replaced value is dropped by the caller, once no
borrow is held (`a_replaced_value_is_left_in_the_next_configuration` in `flui-rendering`).

### Routable derive: specificity order, nested prefixes, compile-time checks, hidden helpers

**Oracle:** The shape follows Dioxus 0.7's `#[derive(Routable)]`, with `#[route("…")]` per
variant and `#[nest("…")]` for a child route type below a prefix.

**Choice:** `#[derive(Routable)]` (ADR-0330 §1, ADR-0443 §1, ADR-0548 §1) reads each variant as a
`#[route]` pattern (with optional `returns = T`, `root`, and zero or more `#[redirect("...")]`
aliases) or a `#[nest]` prefix (with optional `branches`) and checks all of them while expanding:
a leading `/`, no empty segment, no `?`, `#` or `%`, no trailing `/` (a prefix may be `/` alone);
each `:param` (or a single trailing `:..catchall` bound to `Vec<T>`) names one field and each
field one parameter; every `#[redirect]` alias binds the exact same path parameter set as its
`#[route]` and collides with no other `#[route]` or `#[redirect]` shape; no two patterns, and no
two prefixes, of the same shape; no two fields of a variant that read one query key. A `#[nest]`
variant holds exactly one `Nested<C>` field, the only field type that marks a child, beside a
named field per prefix parameter; it takes no `#[query]` on any field, the child's included, and
no `returns`, `root` or `#[redirect]`, and a `Nested<_>` field in a `#[route]` variant is refused.
A tuple variant is a `#[nest]` variant whose `Nested<C>` field stands alone. A generic enum, a
struct and a missing, doubled or over-long attribute are errors with the span on the literal or
item at fault.

The child field is found by the last segment of its type's spelling, `Nested<…>`: a macro sees
no types, so an application's own type named `Nested` is read as a child field, and in a
`#[route]` variant refused as one (`routable_ui/fail/a_type_of_its_own_named_nested.rs`).

`from_path` tries the `#[route]` patterns by specificity, not declaration order: shorter first,
then segment by segment with a literal above a parameter, so `/s/new` wins over `/s/:slug`. Then
it tries the prefixes, more segments first and a literal above a parameter, and hands the rest
of the location to the child. It reads at most as many segments as the longest pattern or
prefix into `Segments<N>`, an array on the stack of `RouteSegment`s, each the segment as the
location's canonical text spells it. A candidate matches a slice pattern of the segment count,
compares each literal with `RouteSegment::decodes_to`, which decodes escapes byte by byte as it
compares, and decodes a segment only to parse it into its field with `FromStr`. A child reads its
part of the location in place through `Routable::__from_ref` and a `RoutePathRef`, and answers
`ParseFailure`, which names no location, so a parse three levels deep allocates only what its
values hold, escaped and non-ASCII literals included; a `#[query]` field reads the query pairs
decoded, one copy per escaped key or value it passes
(`a_nested_location_allocates_only_its_values`). A child that matches nothing lets the next
candidate try; the first field that fails in a candidate whose literals matched, a child's
included, is the `Param` error when nothing matches in full, otherwise `NoMatch`, and both name
the whole location.

Each `#[nest]` variant gets a marker type, an empty enum, and `impl Nest<Marker>`, whose
`Child` is the child type. The trait is keyed by the variant, not the child, so one child type
under two prefixes gives two impls, where an impl keyed by the child would be written twice
(E0119). The expansion spells the child type in that impl and in `From<C>`; the parse, the print
and the values it builds reach it through the impl (`__derive::nested`, `child_path`,
`Matcher::nested`), so a child that is not `Routable` is reported once, on the field, by the
bound of `Nest::Child`. `__nest_site` maps a value to its variant's `NestSite`, for code that
holds a value and no marker. `From<C>` is generated for a variant with no prefix parameter when
no other `#[nest]` variant holds a child of the same name: a macro sees spellings, so
`SettingsRoute` and `crate::SettingsRoute` are one name (the last path segment with its
arguments) and neither variant gets `From`. One type under two names (an alias, or
`Page<a::T>` beside `Page<T>`) is a case it cannot see through: the two variants get two `From`
impls of it, and rustc reports the second at its field (E0119), where the author spells both the
same way (`routable_ui/fail/one_child_type_spelled_two_ways.rs`); an application's own
`impl From<C>` for the route type conflicts with the generated one the same way.

The generated code calls only `flui_widgets::__derive` (`Segments`, `Matcher`, `ParseFailure`,
`Nest`, `NestSite`, `Branched`, `nested`, `child_path`, `child_result_type`, `child_is_root`,
`child_same_page`, `child_back_stack_canonical`, `child_is_catch_all`, `assert_segment`,
`assert_query_defaulted`, and the `RoutePath`, `RoutePathRef` and `RouteParseError` it names), a
`#[doc(hidden)]` module with no semver promise, so `RouteParseError` stays `#[non_exhaustive]`;
`assert_segment` is spanned at each field type, so a missing `FromStr` or `Display` is reported
on the field.

**Tests:** the parser, ordering and shape rules in `src/derive/routable/pattern.rs`; the
refusals and the `From` rule in `src/derive/routable.rs`
(`every_refusal_of_a_nest_variant_is_reported_once`,
`from_is_generated_for_a_child_type_one_variant_nests_without_parameters`);
`crates/flui-widgets/tests/routable_ui.rs` (trybuild pass and fail cases) and
`crates/flui-widgets/tests/routable_derive.rs` (the proptest round trips, nested parsing, its
allocations, and one child type under two nests).
