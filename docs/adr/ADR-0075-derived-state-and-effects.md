# ADR-0075: Effects on the UI runtime-scoped signal graph

- **Status:** Proposed (2026-09-22)
- **Date:** 2026-09-22
- **Related:** [ADR-0074](ADR-0074-realm-scoped-signals.md) (this was split from it),
  [ADR-0640](ADR-0640-a-value-worked-out-from-others-wakes-its-readers-only-when-it-changed.md)
  (derived values, decided and built there)
- **Revised:** 2027-01-01: derived values left this record for ADR-0640, and effects are what is left

`Effect` shipped with derived values in the first signals prototype (PR #1242, reverted there) and
was split out of ADR-0074 because that prototype was wrong in ways an effect layer must get right
before it is a contract. Nothing here is implemented; the prototype's code
(`git show 5c3922b4 -- crates/flui-view/src/reactive/mod.rs`) is a reference for what *not* to
keep.

## Context

ADR-0074 (Accepted) gives the view layer UI runtime-owned `Signal<T>` values, and ADR-0640 values
worked out from them. An application also needs **effects**: persist to disk, push to an
`AnimationController`, log, run after a change and outside any build.

## What the prototype got wrong (requirements for this design)

1. **Effects never ran in the product.** `run_effects` was called only from
   `HeadlessBinding::pump_frame` (`crates/flui-testing`); `draw_frame_impl` in
   `crates/flui-view/src/binding.rs` and every runner in `flui-app` never invoked it. The
   green integration test proved the harness, not the product. Requirement: the effects
   phase is a named phase of the **binding's** frame (`build → effects → layout → paint`)
   with a test that drives `draw_frame`, not `pump_frame`, and the desktop/android/web
   runners are enumerated as call sites.
2. **A panic inside an effect poisoned the graph**, and the pending-effects list was lost with it.
   Requirement: pending work survives a panicking effect, and the panic is contained the way
   `build_or_recover` contains a `build` panic.
3. A write whose only readers are effects must still **wake the frame** (under
   `ControlFlow::Wait` nothing else would), through a wake-only path on the external
   scheduler, or the ADR must say effects run only when something else wakes a frame.
4. A LayoutBuilder-scoped drain in the same frame can absorb an effect's write
   (`build_owner.rs` `service_child_requests_impl`), so "lands in the next frame" is
   only true for the main build phase; the guarantee must be stated precisely.

## Decision (proposed)

Design `Effect` as a `Copy` handle into ADR-0074's UI runtime arena, owned by its creating element
or the UI runtime, with the four requirements above as acceptance criteria, each backed by a test
that fails against the reverted prototype:

| Requirement | Test |
|---|---|
| effects run in the product frame | a `flui-view` binding test drives `draw_frame` and observes the effect; grep-guard that every runner's frame closure calls the effects phase |
| panic containment | an effect that panics leaves the graph reading normally and the other pending effects run |
| wake on effect-only write | scheduler counter shows one frame request |
| same-frame absorb | documented and asserted, whichever way it is decided |

The reader registry, the arena, `SignalSlot` identity and the run-time refusals are
inherited from ADR-0074 unchanged; this ADR adds a node kind, not a second graph.

## Consequences

Until this ADR is accepted, application code runs side effects from callbacks, `did_update_view` or
UI runtime commands.

## References

ADR-0074 §5; PR #1242; [`docs/research/state-model-2026.md`](https://github.com/vanyastaff/flui/blob/083b0f75da003030e908d107825e9f4db4e54437/docs/research/state-model-2026.md).
