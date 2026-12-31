# ADR-0448: A derived view without `PartialEq` compares field by field

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0412](ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md) §1 only (a derived view without `PartialEq` is never equal)
- **Related:** [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (the
  same allocation is not built again), [ADR-0074](ADR-0074-realm-scoped-signals.md) (§5.7:
  `build` is a function of the view, the state and what it reads through the framework),
  [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md) (code compiled per
  view type)
- **Revised:** 2026-12-29: a model, a field of one and a read signal are `ViewValue` beside a
  signal (ADR-0549 §2)
- **Sources:** `flutter/flutter@493b58a7` (3.50.3)
  `packages/flutter/lib/src/widgets/framework.dart:384` (`Widget.canUpdate`: same runtime type
  and key), `:3607` (`Widget.operator ==` is `identical`) and `:4032` (`updateChild` skips a
  child only when its widget is the identical object); Jetpack Compose,
  [Strong skipping mode](https://developer.android.com/develop/ui/compose/performance/stability/strongskipping)
  (default since Kotlin 2.0.20: stable parameters compare by `equals`, unstable ones by
  instance) and its
  [design note](https://android.googlesource.com/platform/frameworks/support/+/androidx-main/compose/compiler/design/strong-skipping.md);
  [React Compiler 1.0](https://react.dev/blog/2025/10/07/react-compiler-1) (2025-10-07:
  memoization inferred at build time instead of written by the author)

## Context and problem statement

ADR-0412 §1 lets a derived view skip the rebuild of an equal view when its type is `PartialEq`.
A view the author did not mark rebuilds whenever its parent does, with everything below it.
FLUI's gui-bench page left out the derive on two views: a hover in the sidebar rebuilt the page,
and the page rebuilt every row of the orders table.

| 3 000 orders, headless, release | builds | time |
|---|---:|---:|
| sidebar hover, rows not `PartialEq` | 93 572 | 154 ms |
| sidebar hover, rows `PartialEq` | 391 | 0.6 ms |

At 300 orders the first row is 9 872 builds, so the cost grows with the table and not with the
change. The hit test stays at 70 nodes in both cases. The defect is not in the tree: it is the
opt-in, which ADR-0412 itself names as "the cache every other framework's users forget".

How does a derived view skip an equal rebuild without the author writing `PartialEq`, and
without skipping one whose fields cannot show that two values build the same subtree?

## Decision drivers

- Skipping is the default, as in Compose: a forgotten annotation does not make an edit's cost
  grow with the table.
- A skip is sound by type. A field whose value can change behind an equal comparison (a
  `RefCell`, a `Cell`, a lock, an atomic, a closure capturing any of those) never lets a view
  skip. The compiler decides this from the field's type, not from how it is spelled. Spelling
  is why ADR-0412 Option 6 failed.
- A comparison costs no more than the work that made the value. A parent hands an `Rc` on in
  O(1), so comparing what it points to could cost more than the parent's whole build. An owned
  `Vec` was built by that parent in O(n), and comparing it is a fraction of that.
- An author's own `PartialEq` still decides alone (ADR-0412), and `#[view(always_rebuild)]`
  still declines.
- No bound on `View`, no reflection, no cost for a field type that cannot compare. The choice is
  made at compile time per field.

## Considered options

1. **Field by field through a `ViewValue` trait.** The trait covers values that compare by
   value and hold no interior mutability. Any other field makes the view rebuild, a
   `Copy + PartialEq` one included.
2. **A blanket comparison of every field that is `PartialEq`.**
3. **Keep ADR-0412 and add a lint or a development warning** when a rebuild drives many builds
   of views that cannot compare.
4. **Instance identity for every field**, as Compose's strong skipping treats unstable
   parameters.

## Decision

Chosen option: 1, because it makes skipping the default and holds the soundness rule in a trait
the compiler checks. The views that remain uncompared are named by a measurement of the builds
(§4), which takes the place of option 3's warning.

### §1 The derives compare a view without `PartialEq` field by field

`#[derive(StatelessView)]` and `#[derive(StatefulView)]` write `should_skip_rebuild` in two
lookups, both resolved at the derive's type (`crates/flui-view/src/view/equal.rs`):

```rust
fn should_skip_rebuild(&self, prev: &Self) -> bool {
    use flui_view::__equal::{ByPartialEq as _, ByViewValue as _, Opaque as _, Uncompared as _};
    match (&flui_view::__equal::Pair(self, prev)).whole() {
        Some(equal) => equal, // the view's own `PartialEq` (ADR-0412)
        None => (&&flui_view::__equal::Field(&self.a, &prev.a)).same() == Some(true)
            && (&&flui_view::__equal::Field(&self.b, &prev.b)).same() == Some(true),
    }
}
```

The field lookup finds the first of these that applies:
1. `ByViewValue`: the field type is `ViewValue`.
2. `Opaque`: anything else. It answers `None`, and the view rebuilds.

The view skips only when every field answers `Some(true)`. A view with no fields skips, since
it builds from what the framework tracks alone. A view enum compares only by its own
`PartialEq`. A field whose type names a parameter compares only where the type's bounds say so,
as in ADR-0412 §1.

### §2 `ViewValue` is a value with no interior mutability

```rust
pub trait ViewValue {
    fn same(&self, other: &Self) -> bool;
}
```

`flui_view` implements `ViewValue` for:
- the primitives, `NonZeroU32`, `str`, `String` and `Duration`;
- the values a view holds most: `CreationSite`, `Color`, `Alignment`, `AlignmentDirectional`, `Axis`,
  `RRect`, `TextDirection`, `BoxFit`, `BoxShape`, `Image` (by its pixel buffer's pointer), `Gradient`,
  `DecorationImage`, `BorderStyle`, `TextureId`, `FilterQuality`, the text style values (`TextStyle`,
  `FontWeight`,
  `FontStyle`, `FontFamilyName`, `TextAlign`, `TextDecoration`), and in every coordinate space
  `Offset`, `Point`, `Rect`, `Size`, `Radius`, `Border`, `BorderSide`, `BoxShadow`, `Shadow` and
  `BoxDecoration`; `Edges<T>` (`EdgeInsets`) and `Corners<T>` (`BorderRadius`) of `ViewValue`;
- `&T`, `Box<T>`, `[T]`, `[T; N]`, `Vec<T>`, `SharedSlice<T>`, `Option<T>` and tuples of up to four, all of
  `ViewValue`, compared element by element;
- `Rc<T>` and `Arc<T>` of `ViewValue`, compared by pointer, so an `Rc<RefCell<_>>` or an
  `Rc<dyn Fn()>` is not one;
- `Signal<T>` and `Model<M>`, by the slot, and `Field<M, T>` and `ReadSignal<T>`, by the slot and
  the fields they name (ADR-0549 §2);
- `ValueKey<T>` of `ViewValue` (and `Clone + Hash + Eq`, as `ValueKey` asks).

`#[derive(ViewValue)]` implements it for a struct or an enum whose every field is `ViewValue`.
A field that is not (a `RefCell`, a `Cell`, a lock, a closure, a type that holds one) fails to
compile at that field. Other types implement it with their first caller.

A `Copy + PartialEq` type is not a `ViewValue` on that ground alone. `Copy` rules out a cell held
by value but not one behind a reference: `&Cell<T>` is `Copy`, and its `PartialEq` reads the cell,
so two views holding the same `&'static Cell<T>` would compare equal while it changes (and a
`&RefCell` borrowed at that moment would panic). An application's `Copy` value derives
`ViewValue`, which refuses such a field.

### §3 What a comparison costs

`Rc` and `Arc` compare by pointer, so handing one on costs one comparison. Two allocations of
equal values are two values, as Compose treats an unstable parameter.

An owned collection compares element by element. Measured in release on the cloud container
(4 cores, Xeon 2.3 GHz):

| elements | compare 2 equal `Vec`s | build that `Vec` (clone) |
|---:|---:|---:|
| 300 | 0.7 µs | 7.7 µs |
| 3 000 | 6.0 to 6.7 µs | 69 µs |
| 30 000 | 76 to 173 µs | 715 µs |

The parent made the vector in its build, so the comparison adds a tenth to a quarter of that
build: about 6 µs at 3 000 elements. Comparing by length or by identity alone would make every edit of a
list's contents look equal or different by accident.

### §4 A measurement names the views that build and what keeps each from being skipped

`View::uncompared(&self) -> Option<&'static str>` says why a view is not compared: the first
field that is no `ViewValue`, `enum`, `always_rebuild` or, by default, `hand_written`; `None` for
a view that is compared. The derives write it beside `should_skip_rebuild`, from the same lookups.
A build of the program that keeps no creation sites names nothing.

`BuildOwner::profile_builds` counts, while its `BuildProfile` lives, the builds of each view type
at each place of creation, their causes, the time they took without their children, and the equal
views the element skipped. With no profile alive a build pays one check of a list and is not timed.
A build is timed from its `did_change_dependencies` to the views it returns: comparing a view,
`did_update_view` and the render object belong to the pass over its parent's children and are in no
view's time.
`perf.stop` reports the costliest views of its span from it, and `flui perf views` prints them.

It is a measurement a person or an agent asks for, not a warning: a view that rebuilds with its
parent is a cost only where it builds often or for long, which the counts show and a warning at
the type cannot.

### Consequences

- Good, because a view whose fields compare skips an equal rebuild with no annotation on the
  view: a row of a `ValueKey<u32>` and a record that derives `ViewValue`, or a card of a `u32`
  and three `Signal`s.
- Good, because the soundness rule is a trait bound. A record that hides a `RefCell` cannot
  derive `ViewValue`, so a view holding it rebuilds.
- Bad, because a view without `PartialEq` that reads something untracked in `build` (a global,
  a clock, a thread-local) now skips an equal rebuild and shows stale content. ADR-0074 §5.7
  already forbids such a `build`, and ADR-0412 asks the same of every `PartialEq` view. Such a
  view marks itself `#[view(always_rebuild)]`.
- Bad, because an application's record type that does not derive `ViewValue`, a `Copy` one
  included, makes its view rebuild until it derives `ViewValue` or the view derives `PartialEq`.
- Neutral, because each derived view's `should_skip_rebuild` grows by one comparison per field.
  This is the same code a derived `PartialEq` emits, compiled once per view type.

### Confirmation

- `a_field_compares_by_its_type` beside the lookup (`crates/flui-view/src/view/equal.rs`): a
  primitive, an owned `Vec`, one `Rc` and two equal `Rc`s, an `Arc`, a `Box`, an array, a
  tuple, each arm of `Option`, a `ValueKey`, a `Duration`, a `Color`, an `EdgeInsets`, an
  `Offset`, a `Copy + PartialEq` value that does not derive `ViewValue`, a `&'static Cell`, a
  shared `RefCell`, a `Cell` and a closure.
- `a_derived_view_without_partial_eq_compares_field_by_field` (a generic record deriving
  `ViewValue` among the fields), `a_field_nothing_can_compare_takes_the_rebuild` and the
  `Valued<T: ViewValue>` rows of `a_derived_view_skips_an_equal_rebuild_by_its_partial_eq` in
  `flui-view`'s `derived_equality`.
- The compile-fail fixture `crates/flui-view/tests/ui/view_value_field_is_a_cell.rs`.
- For §4, `flui-view`'s `build_profile`:
  `a_profile_says_why_each_view_built_and_what_keeps_it_from_being_skipped`,
  `every_view_that_is_not_compared_says_why` and `a_views_time_is_its_own`; `flui-runtime`'s
  `a_report_names_what_each_view_built_and_what_asked_for_it`.

## Pros and cons of the options

### 1. Field by field through `ViewValue`

- Good, because a skip needs no annotation, and a field whose comparison cannot be trusted
  falls back to a rebuild without a compile error.
- Good, because Rust states stability in the type system, which Compose infers with a compiler
  plugin and React with a build-time compiler.
- Bad, because the derive has one comparison per field to emit, and the lookup's three traits
  are hidden API (`flui_view::__equal`).

### 2. Every `PartialEq` field

- Good, because no new trait.
- Bad, because `Rc<RefCell<T>>` is `PartialEq` when `T` is, and compares equal to itself after
  a write: ADR-0412's shared-cell defect, now on by default.

### 3. A lint or a development warning only

- Good, because nothing changes in what skips.
- Bad, because the default path stays the slow one. A warning reaches the author who runs the
  development build at that size; the gui-bench page was written and measured without anyone
  seeing one.

### 4. Instance identity for every field

- Good, because one pointer comparison per field.
- Bad, because a Rust view is rebuilt as a fresh value: every owned field is a new instance, so
  nothing would skip except `Rc` fields handed on.

## More information

Flutter's counterpart is `Widget.canUpdate` with the identity check in `Element.updateChild`. A
widget is reused when its runtime type and key match, and skipped only when it is the identical
object, so only a `const` widget or a cached instance skips (framework.dart:384, :3607, :4032).
A row built from data at run time cannot be `const`. In Flutter it rebuilds whenever its parent
does, and the remedy is moving state into a smaller widget. FLUI keeps the identity check
(ADR-0245) and adds equality by value, so the row skips as written.

Compose compares stable parameters by `equals` and unstable ones by instance. Stability comes
from a compiler analysis, and an unstable mutable value passed as the same instance skips even
after it changed. Here the `ViewValue` bound decides at compile time, and a cell never compares.

Revisit if a field type common in views turns out to need `ViewValue` and has none, or if a
measured edit shows the comparison of a large owned collection costing more than the rebuild it
saves.
