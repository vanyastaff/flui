# ADR-0454: A view's comparison says when nothing could compare

- **Status:** Accepted (2026-12-15)
- **Date:** 2026-12-15
- **Supersedes:** [ADR-0412](ADR-0412-a-derived-view-that-is-partialeq-skips-the-rebuild-of-an-equal-view.md)
  §1 and §3 and [ADR-0448](ADR-0448-a-derived-view-without-partialeq-compares-field-by-field.md)
  §1, for the method's shape only (`should_skip_rebuild -> bool`); what compares and what skips is
  unchanged
- **Related:** [ADR-0245](ADR-0245-a-view-handed-back-unchanged-is-not-built-again.md) (the
  identity check that runs first), [ADR-0405](ADR-0405-an-elements-view-independent-code-is-compiled-once.md)
  (code compiled per view type), [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  (perf scenario counts)
- **Sources:** Jetpack Compose,
  [Diagnose stability issues](https://developer.android.com/develop/ui/compose/performance/stability/diagnose)
  (the compiler reports each composable that is not skippable and the parameter that made it
  so, and Layout Inspector counts recompositions and skips per composable); React,
  [`<Profiler>`](https://react.dev/reference/react/Profiler) (a render's phase and cost, with
  the reason a component rendered shown by the DevTools profiler)

## Context and problem statement

ADR-0448 makes a derived view skip an equal rebuild by comparing its fields through
`ViewValue`. A field nothing can compare (a callback, a shared cell, a record that does not
derive `ViewValue`) makes the view rebuild with its parent, and nothing says so: the method
answers a `bool`, so a rebuild because two values differ and a rebuild because nothing could
tell look the same to the element, the build report and the author. ADR-0448's Decision left
that report to its own change.

What does a view's comparison answer, so that a rebuild no comparison decided is counted and
named, without adding work to a release frame?

## Decision drivers

- The answer that drives the dispatch also carries what the report needs: one comparison per
  offer, no second pass over the fields.
- A release frame does no more than before: no allocation, no string, a counter that is an
  integer add.
- The field that blocked a comparison is named in the development build, where the author can
  act on it, and a view type is named once per owner, not every frame.
- No process-global state (AGENTS.md, "Rules a reader holds"): the count belongs to the build
  owner that ran the rebuild.

## Considered options

1. **`View::compare(&self, held: &Self) -> ViewComparison`**, an enum of `Same`, `Differs` and
   `Uncompared { field }`, replacing `should_skip_rebuild`.
2. **Keep `should_skip_rebuild -> bool` and add `fn uncompared_field(&self) -> Option<&str>`.**
3. **A compile-time report from the derive**, as Compose's compiler lists the composables it
   cannot skip.
4. **A thread-local counter the derive bumps.**

## Decision

Chosen option: 1, because the one call that decides the skip also says why it did not, and the
dispatch counts from that answer.

### §1 The method answers a `ViewComparison`

```rust
#[non_exhaustive]
pub enum ViewComparison {
    Same,
    Differs,
    Uncompared { field: Option<&'static str> },
}

trait View {
    fn compare(&self, held: &Self) -> ViewComparison where Self: Sized {
        ViewComparison::Uncompared { field: None }
    }
}
```

`Same` skips the rebuild. `Differs` and `Uncompared` take it, as `false` did. The default is
`Uncompared { field: None }`: a view that states no comparison rebuilds, as before, and is
counted. `ViewComparison::of_equal(bool)` is the answer of a view compared whole.

### §2 What the derives answer

A view type with `PartialEq` answers `of_equal(self == held)` (ADR-0412). One without compares
each field through `ViewValue` (ADR-0448): a field that differs answers `Differs` at once; else
the first field nothing can compare names the answer, `Uncompared { field: Some("on_tap") }`
(`"0"` for a tuple struct's first field); else `Same`. A field that differs decides over one
that cannot compare, since that rebuild was needed whatever the other field held. A view enum
without `PartialEq` answers `Uncompared { field: None }`, and `#[view(always_rebuild)]` keeps the
default.

### §3 The build owner counts and names uncompared rebuilds

The element that takes an offered view whose comparison answered `Uncompared` bumps the build
owner's count, beside its mount and unmount counts. `FrameBuildReport::builds_uncompared` and
`BuildTotals::builds_uncompared` read it, so a frame's report and a harness's bracket of totals
show it, and `flui_testing`'s `FrameReport` sums it with the rest of the build section.

In a debug build the owner also keeps, per pass, which view types and fields those were, in a
table of 16 pairs that is reserved once and never grows. A pair that finds it full takes the
place of the pair with the fewest rebuilds and starts from that count plus one (the
space-saving count of Metwally, Agrawal and El Abbadi), so a pair that took more than a
sixteenth of the pass is in the table. When a pass ends with at least 64 uncompared rebuilds, it
gives one `tracing` warning (target `flui_view::rebuild`) naming the most frequent view type no
earlier warning named, weighed by its rebuilds over every field, and the field that took most
of them; past a full table the counts are an upper estimate. An owner names at most 16 view
types. The warning is given after the table is released, within the owner's turn as every other
`tracing` event of a build. A release build compiles none of this and keeps the integer alone.

A hand-written view whose comparison is a closure's identity answers `Uncompared` with the
closure's field when the identity differs: `LayoutBuilder` and `SliverLayoutBuilder` name
`builder`.

### Consequences

- Good, because the author sees which field keeps a view from skipping, by name, in the build
  they run while developing, and a test or a perf scenario can hold the count at zero.
- Good, because a release frame pays one integer add per uncompared rebuild and nothing per
  skipped or differing one.
- Bad, because every hand-written view that does not override `compare` counts, the framework's
  own render views among them: a count is read against the views a change touched, not as an
  absolute.
- Bad, because `compare` is a rename of a public method: every hand-written override moves in
  this change, and an application's override does not compile until it answers a
  `ViewComparison`. Pre-1.0 this is the shape to keep.
- Neutral, because the perf scenarios' files do not hold `builds_uncompared` yet: the frame
  report's counter list (`flui_testing`'s `COUNTERS`), whose keys every file must name, gains
  it in the change that writes every file with its count.

### Confirmation

- `a_derived_view_skips_an_equal_rebuild_by_its_partial_eq`,
  `a_derived_view_without_partial_eq_compares_field_by_field`,
  `a_field_nothing_can_compare_takes_the_rebuild` (the named field, a raw name without its `r#`,
  a differing field deciding before or after an uncompared one, a tuple field by its index),
  `a_layout_builder_compares_its_builder_by_identity`,
  `a_sliver_layout_builder_compares_its_builder_by_identity` (beside a constant named `field`,
  which the expansion does not capture) and
  `a_view_marked_always_rebuild_is_taken_though_it_compares_equal` in `flui-view`'s
  `derived_equality`.
- `a_rebuild_no_comparison_could_skip_is_counted` in `flui-view`'s `build_totals`: a rebuild of
  a column, two callback views, a changed counter and blank views counts three, in the frame's
  report and in the totals, and an idle frame counts none.
- `a_pass_with_many_uncompared_rebuilds_names_its_most_frequent_view_once`,
  `a_frequent_view_that_arrives_after_the_table_is_full_is_named`,
  `a_view_type_is_weighed_by_its_rebuilds_over_every_field`,
  `the_tables_do_not_grow_past_their_first_reservation` and
  `an_owner_names_a_bounded_number_of_view_types` beside the table
  (`crates/flui-view/src/owner/build_owner/uncompared_views.rs`), and
  `the_end_of_a_pass_names_the_view_it_rebuilt_uncompared` beside the build report, for the
  pass's own count reaching the table.

## Pros and cons of the options

### 1. `compare -> ViewComparison`

- Good, because the reason is a value of the answer the dispatch already reads.
- Good, because `#[non_exhaustive]` lets a later answer (a comparison that ran out of a budget)
  join without breaking a match.
- Bad, because the derive emits a `match` per field instead of an `&&` chain: a few more
  instructions per field, compiled once per view type.

### 2. A second method beside the `bool`

- Good, because `should_skip_rebuild` keeps its name.
- Bad, because the dispatch compares twice to learn why, or the second method guesses the field
  without comparing, which cannot tell a differing field from an uncompared one.

### 3. A compile-time report

- Good, because it costs no run time at all, as Compose's compiler report.
- Bad, because a derive cannot write a file the author reads, and the report would list every
  view with a callback, most of which rebuild only when their parent changed anyway. The run-time
  count shows the views that rebuild in the frames that matter.

### 4. A thread-local counter

- Good, because the derive could bump it without reaching the owner.
- Bad, because it is process-global state, shared by every runtime on the thread, and a test
  that reads it sees another window's rebuilds.

## More information

Flutter has no counterpart in the framework: a widget is skipped only when it is the identical
object, and Flutter DevTools' rebuild counts per widget come from the inspector, not from a
reason the element records. Compose names the unstable parameter at compile time and counts
skips in its Layout Inspector; React's profiler shows why a component rendered. FLUI records
the reason where the decision is made, so the count is exact and the name costs nothing in
release.

Revisit if a frame's count is dominated by the framework's own hand-written views, which would
make them the next to answer `Same` where their fields compare.
