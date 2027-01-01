# flui-testing

**Test support for FLUI**: a headless host that pumps the product frame
transaction, the scenario tester of applications and widgets built on it, virtual-clock gesture
replay, and accessibility queries.

`HeadlessHost` hosts a `UiRuntime` the way a runner does, over a headless
window and frame sink, and drives every frame through `UiRuntime::pump` on a
virtual `ManualClock`: the UI runtime's frame time, its gesture-arena deadlines
(long-press, double-tap windows) and its produce gate all read that one
clock, so time-based behavior is tested deterministically — no real timers,
no flaky sleeps. `flui_testing::scenario::Tester` mounts a widget tree in one,
finds, acts and expects by what the window announces, and reads what a frame
laid out and painted.

Part of the [FLUI](https://github.com/vanyastaff/flui) workspace — pre-release,
consumed by path (not published to crates.io). It sits above the frame runtime
(`flui-runtime`) and the widget catalog, and below `flui-app`: production apps
use `flui-app`'s real event loop; tests pump the same UI runtime here.

```rust,ignore
let mut t = Tester::mount(Semantics::new().label("Hold").child(GestureDetector::new().on_long_press(..)));
t.long_press(&find::text("Hold")); // held past the deadline, on the window's virtual clock
t.expect(&find::text("Held"), matcher::exists());
t.finish(); // audits the last frame
```

## Scope

Implemented:

- **The headless host** (`host::HeadlessHost`) — a `UiRuntime` over a
  `HeadlessWindow` and a `HeadlessSink`, pumped on a `ManualClock`. A frame
  failure the UI runtime contains is raised after the pump, and the first one of a
  pump stays authoritative over a later unwind.
- **The scenario tester** (`scenario`): `Tester` over a headless window, acting
  through the window's agent (ADR-0400). It finds by role and name, its verbs
  check their target before they act, a `Gesture` plays a pointer, a wheel, a
  trackpad or keys, a `HeldPointer` keeps a contact down between two steps,
  `semantics_action` asks a node for an action by name and `audit` runs the
  rules of `audit.screen` (`expect_finding` names one the last frame breaks on purpose).
  `explain` and `explain_against` say how far a content is off a centre, how large the gaps
  beside an element are, and which padding, alignment or spacing did it (ADR-0582).
- **Fixtures** (`fixture`): `Constrain` lays a child out under constraints the window does not
  give, `SharedSignal` is a value the test writes, `SignalProbe` the signals an event callback writes.
- **Independent cadences** — two presentations that need their own clocks
  are two hosts, each pumped on its own `ManualClock` (ADR-0083 §4).
- **Deterministic input replay** (`replay`) — gestures scripted as data with
  explicit virtual-time offsets, replayed by advancing the clock, so a
  long press is held and a fling is sampled the way the script says.
- **Accessibility queries** (`a11y`) — the assembled semantics tree as AccessKit
  nodes, queried by role.
- **The text-store conformance kit** (`text_store_kit`, ADR-0090).
- **Per-frame work counts** — `Frame::report` after a scenario tester's `pump` is
  a `FrameReport`: what the build owner built and mounted, the pipeline's phase
  counters, the test-only probes (render objects created, nodes hit-tested,
  paragraphs shaped) and the scene patch's cost, differenced across the frame;
  `Tester::measure` returns what a step asks of the heap and the same report
  over its whole window. The counted perf scenarios live in `flui-widgets`' `perf` test target
  (held to their baseline by `FLUI_PERF_BASELINE`; see docs/testing.md).

This crate is the workspace's **test-support** package, not just one driver.
Fake platform capabilities and golden-image helpers belong here as they land,
so a test-only API never has to be smuggled into a shipped crate behind a
`testing` feature.

**Dependency rule.** Runtime and framework crates may take a *development*
edge into this crate and nothing more; a normal edge would link the test
driver into production binaries. No crate below it takes one, and
`flui-widgets` forbids reaching it (`reach-forbid`). The

## Checking an interaction

Establish the initial state, identify one subject, dispatch the event, then
assert the changed state after pumping the required frames. `A11yTree::find`
and `find_by_label` refuse ambiguous subjects; an indexed `find_all` result
does not establish uniqueness. Check the subject's value, toggle state or
geometry, rather than merely confirming that a textbox or button exists.

A delivered semantics action is not a completed effect. A `GestureDetector`
can defer its tap callback to a later frame, and a callback can schedule a
rebuild for the following frame. Advance time deliberately for animation or
gesture deadlines; a zero-duration pump does not advance the virtual clock,
and one pump is not a general guarantee that work has settled. Keep finite
frame/time bounds when waiting for an observable condition.

The host checks product build, layout, paint recording, semantics assembly
and synthetic input on bundled fonts. Its sink records scenes without a GPU
or native compositor, so recorded paint does not prove visible pixels or
presentation. GPU readbacks need the engine tests; system-font fallback,
native event translation, IME integration and OS accessibility need native
checks. `A11yTree` exposes the raw root-reachable AccessKit payload, including
hidden and transparent nodes. Platform adapters and the development agent
apply additional filtering before exposing their trees.

## Documentation

Every public item is documented (`#![deny(missing_docs)]`); build locally with
`cargo doc -p flui-testing --open`. The invariants live in
[`ARCHITECTURE.md`](ARCHITECTURE.md).

## License

MIT OR Apache-2.0, per the workspace license.
