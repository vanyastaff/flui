# ADR-0578: One shell is one value of its nest prefix, compared by `==`

- **Status:** Implemented (2026-12-31)
- **Date:** 2026-12-29
- **Supersedes:** [ADR-0443](ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md)
  the printed prefix as what tells one run from another (§2), and `Nest::prefix` (§1), which only
  that comparison read
- **Related:** [ADR-0548](ADR-0548-routable-supports-redirects-catch-all-roots-in-place-queries-and-navigation-blockers.md)

## Context and problem statement

ADR-0443 §2 makes a run, the entries one shell shows, of consecutive entries of one `#[nest]`
variant with the same **printed** prefix. `RouterHandle::go` compares pages by `==`: it keeps the
entries equal to those it derives, and updates in place a page whose path parameters are equal
(ADR-0548 §1). A parameter whose `==` is looser than its `Display`, a team name compared without its
case for one, is then equal for `go` and different for the run. `go("/team/core/files?sort=b")` over
`/team/Core/files` kept the entry in the run of `Core`, and `Restore::park` refused the tabs saved
with that stack (`MixedRun`), so an application could not restore what `RouterHandle::save` gave it.

## Decision drivers

- One stack reads the same to an edit, to `save` and to `Restore`.
- Two spellings of one thing do not open it in two shells.
- Comparing two entries costs nothing: a `push` and a `go` compare one prefix per level.
- A rule the compiler holds rather than a sentence in the documentation.

## Considered options

1. Runs compare the prefix parameters by `==`, and a prefix parameter is `Eq`.
2. Runs keep comparing the printed prefix, and `go` compares it too before it updates in place.
3. Runs keep comparing the printed prefix, and the mismatch is recorded as a gap.

## Decision

Option 1.

1. **A run is one value of the prefix.** Consecutive entries of one `#[nest]` variant are in one run
   when the parameters of its prefix are equal by `==`. Each entry keeps the spelling it was opened
   with, so its location prints as it was given. The derive writes the comparison as
   `__derive::Nest::same_prefix(&self, other: &Self) -> bool`; nothing is printed for it.
2. **A prefix parameter is `Eq`.** The generated comparison goes through
   `same_param<P: Eq>(own: &P, theirs: &P) -> bool`. A value not equal to itself (a NaN) would leave
   the run it is in, and the tabs parked there would be lost; an `f64` prefix parameter does not
   compile. A page's own path and query parameters keep `PartialEq`.

### Consequences

- Good, because an edit, `save` and `Restore` agree on which entries share a shell.
- Good, because comparing two entries no longer builds two `RoutePath`s.
- Bad, because an application with a floating-point prefix parameter wraps it in a type of its own
  that is `Eq`.
- Neutral, because the shell of a run shows the spelling of its bottom entry, whatever spelling a
  page above it was opened with.

### Confirmation

- The compiler: `routable_ui/fail/nest_prefix_param_not_eq.rs`.
- `a_prefix_that_is_equal_but_printed_otherwise_continues_its_run`: a `go` and a `push` to another
  spelling stay in the shell, and the saved stack is accepted with its parked tab.
- `a_prefix_of_two_parameters_compares_both`.

## Pros and cons of the options

### 1. By `==`, with `Eq`

- Good, because it is the comparison `go` already makes.
- Bad, because two spellings of one location share a shell, so an application that means them as two
  things has to say so in its type's `==`.

### 2. By the printed prefix in `go` as well

- Good, because the run rule stays as it is.
- Bad, because `go` still keeps the entries below by `==`: over `[/team/Core, /team/Core/item/1]`,
  `go("/team/core/item/1?sort=b")` keeps the lower entry and adds the upper one in a second run, so
  one team opens in two shells.

### 3. A recorded gap

- Good, because nothing changes.
- Bad, because a stack `save` returns can be refused by `Restore`, and only an application whose
  parameter compares loosely finds out, at run time.

## More information

Flutter's nested navigation has no value to compare: a shell route of `go_router` is matched by its
pattern, and its parameters are strings. A change of the `Routable` derive that lets a parameter say
how its spellings are made canonical would reopen §1.
