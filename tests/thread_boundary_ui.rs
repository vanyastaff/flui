//! Compiler diagnostics for facade authority and owner-thread boundaries.

#[test]
fn thread_boundary_ui() {
    let cases = trybuild::TestCases::new();
    cases.pass("tests/ui_pass/facade_runtime_seam.rs");
    cases.pass("tests/ui_pass/owner_callbacks.rs");
    cases.pass("tests/ui_pass/lifecycle_registry.rs");
    cases.compile_fail(
        "crates/flui-animation/tests/compile_fail/driven_controller_has_no_bare_dispose.rs",
    );
    cases.compile_fail("crates/flui-animation/tests/compile_fail/registering_a_bare_controller_does_not_compile.rs");
    cases.compile_fail("crates/flui-animation/tests/compile_fail/a_registry_handle_has_no_tick.rs");
    cases.compile_fail(
        "crates/flui-animation/tests/compile_fail/spring_description_is_not_a_literal.rs",
    );
    cases.compile_fail(
        "crates/flui-objects/tests/compile_fail/clip_source_token_has_no_public_field.rs",
    );
    cases.compile_fail(
        "crates/flui-objects/tests/compile_fail/clip_source_token_has_no_raw_value.rs",
    );
    cases.compile_fail(
        "crates/flui-objects/tests/compile_fail/a_pair_of_tracks_is_not_the_motion_of_a_scale.rs",
    );
    cases.compile_fail("tests/ui/thread_boundary/*.rs");

    // The unstable input vocabulary is reachable exactly when the additive
    // feature is on (ADR-0213 §5, ADR-0210 §9); trybuild builds the fixtures
    // with this crate's features.
    if cfg!(feature = "unstable-input") {
        cases.pass("tests/ui/unstable_input/*.rs");
    } else {
        cases.compile_fail("tests/ui/unstable_input/*.rs");
    }
    // `#[flui::main]` leaves a desktop function as it is and refuses, on
    // every target, an entry Android could not call.
    cases.pass("tests/ui/entry/pass/*.rs");
    cases.compile_fail("tests/ui/entry/fail/*.rs");
    // The escape hatch exists exactly with the `native` feature, and each
    // system's module exactly on that system (ADR-0254 §8, R3.9).
    const HOST_WINDOW: &str = "tests/ui/native/host_window_needs_native.rs";
    const WINDOWS: &str = "tests/ui/native/windows_extension_needs_windows.rs";
    const MACOS: &str = "tests/ui/native/macos_extension_needs_macos.rs";
    if cfg!(feature = "native") {
        cases.pass(HOST_WINDOW);
        if cfg!(windows) {
            cases.pass(WINDOWS);
        } else {
            cases.compile_fail(WINDOWS);
        }
        if cfg!(target_os = "macos") {
            cases.pass(MACOS);
        } else {
            cases.compile_fail(MACOS);
        }
    } else {
        cases.compile_fail(HOST_WINDOW);
    }
    // The core host's test doubles are named at `flui_native::testing`, which exists
    // only with its `scripted` feature. The facade's `testing` turns it on through
    // flui-app, and a workspace build has that on for the examples' tests, so the
    // refusal is read in a build of this package alone. CI holds the rule itself in
    // `the_headless_doubles_reach_a_consumer_only_through_testing`.
    const HEADLESS_DOUBLES: &str = "tests/ui/native/headless_doubles_need_scripted.rs";
    if cfg!(feature = "testing") {
        cases.pass(HEADLESS_DOUBLES);
    } else {
        cases.compile_fail(HEADLESS_DOUBLES);
    }
    // A capability crate is reachable through `flui::services` exactly with
    // its facade feature (ADR-0154 §8).
    const SYSTEM: &str = "tests/ui/services/system_needs_system.rs";
    // A workspace build has `web-page` and `video` on for the gallery, and with them a
    // `flui::services`.
    const BESIDE_ANOTHER: &str = "tests/ui/services/system_needs_system_beside_a_service.rs";
    if cfg!(feature = "system") {
        cases.pass(SYSTEM);
    } else if cfg!(any(feature = "video", feature = "web-page")) {
        cases.compile_fail(BESIDE_ANOTHER);
    } else {
        cases.compile_fail(SYSTEM);
    }
}
