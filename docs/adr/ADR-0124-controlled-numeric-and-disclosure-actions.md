# ADR-0124: Controlled numeric and disclosure actions preserve their meaning

- **Status:** Accepted (2026-10-05)
- **Date:** 2026-10-05
- **Revised:** 2026-12-31: widget verification scenarios run directly in `crates/flui-widgets/tests/{semantics,focus,catalog_slider,catalog_disclosure}.rs`; 2027-01-01: the tests are named by the module that holds them.
- **Superseded-by:** [ADR-0203](ADR-0203-semantics-vocabulary.md), in part: the action bit
  assignments (bits 27–29 and the reserved bits 23–25). The meaning of the actions stands.
- **Supersedes:** [ADR-0095](ADR-0095-agent-protocol-schema-crate.md), in part: its
  in-process route of `expand` and `collapse` to the tap handler, with the double-toggle race
  it leaves open, and a numeric `set_value` that arrives without its number.
- **Related:** [ADR-0080](ADR-0080-agent-protocol-desktop-contract.md), whose wire
  vocabulary (`expand`, `collapse`, `set_value`) is unchanged

## Decision

Expand and collapse are distinct requests, never activation aliases. A node
with an expanded state that registers neither discrete action but has a tap
handler still offers the one transition its state allows; the owner routes it
to that handler, which carries no direction, so repeated requests before the
next frame can toggle it back. Numeric
setters carry a finite numeric payload independently of text editing. The
platform listener translates the entire request before admitting it to the
presentation inbox. Existing action bits remain unchanged; expand, collapse
and numeric setters use bits 27, 28 and 29, preserving reserved bits 23–25.

`NumericRange` is an immutable checked value: finite value and bounds,
inclusive membership, and a finite positive step. A zero span is valid.
The step describes adjustment proposals and does not quantize numeric setters.
The semantics owner validates incoming payloads against its current range
when it resolves the request, and the request is invoked as soon as it resolves.

`Slider` and `Disclosure` are controlled widgets: events propose changes through
`EventContext`; the parent commits them by supplying a new value or expansion state.
Their public types are available through the existing SDK widget module.
Focus belongs to the mounted lifecycle-acquired node. After a reentrant focus
request, input rechecks attachment and writer authority before proposing.
Disabling or unmounting retires callbacks and prevents retained actions from
reaching replacement controls. Independent callback and view owners enter
terminal custody before arbitrary user code or retirement; a single opaque
user aggregate retains its own double-panic limit.

## Verification

`crates/flui-widgets/tests/semantics.rs` exercises queued platform requests through
actual frame producers. `tests/incremental_flush.rs`
checks numeric admission against the current range, and
`agent::tests` drives discrete and tap-only
disclosure nodes through the wire and platform paths.
`crates/flui-widgets/tests/focus.rs` includes real mounted platform focus.
`crates/flui-widgets/tests/catalog_slider.rs` covers allocated geometry, RTL, finite
extremes, controlled proposals and retired actions.
`crates/flui-widgets/tests/catalog_disclosure.rs` covers retained header focus,
controlled expansion, clipping, disabled actions and retirement competition.
Native accessibility execution remains a separate platform validation obligation.
