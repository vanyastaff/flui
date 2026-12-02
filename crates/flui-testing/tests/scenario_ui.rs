//! Compiler contracts of the scenario `Tester` (ADR-0400 §1, §2, §4; ADR-0406 §3): an acting verb
//! takes a `Find` that names one element, so a finder of many is narrowed (`first`, `nth`, `last`)
//! before a gesture can be aimed at it; a frame is read and recomputed in process, so a scenario
//! over a generic connection can neither read one nor recompute one; and settling moves a virtual
//! clock, so it cannot settle or freeze a frame either.

#[test]
fn trybuild_ui() {
    let cases = trybuild::TestCases::new();
    // `tap_on_many`: a tap aimed at a `Find<Many>` does not compile.
    cases.compile_fail("tests/scenario_ui/tap_on_many.rs");
    // `frame_on_a_connection`: `frame()` on a `Tester<C>` for a generic `C: Connection` does not
    // compile; it exists on `Tester<Headless<_>>` alone.
    cases.compile_fail("tests/scenario_ui/frame_on_a_connection.rs");
    // `settle_on_a_connection`: `settle`, `try_settle` and `freeze_at` on a `Tester<C>` for a
    // generic `C: Connection` do not compile; they need a target whose clock the test moves
    // (`VirtualClock`).
    cases.compile_fail("tests/scenario_ui/settle_on_a_connection.rs");
    // `recompute_on_a_connection`: `recompute` and `try_recompute` on a `Tester<C>` for a generic
    // `C: Connection` do not compile; a frame computed whole is read in process, on
    // `Tester<Headless<_>>` alone.
    cases.compile_fail("tests/scenario_ui/recompute_on_a_connection.rs");
}
