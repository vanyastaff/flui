//! A runtime's render owners lease their seals through one `RenderOwners` (ADR-0565 §3): a table
//! that leases none refuses the runtime, or the presentation, typed.

use flui_foundation::generation::{SealLease, SealPool, SealRefused};
use flui_foundation::markers::Render;

use super::*;
use crate::ui_runtime::{AssemblyRefusal, RefusedAssembly};

/// Every seal of `table` still free, held as bare leases.
fn hold_every_free_seal(table: &'static SealPool<Render>) -> Vec<SealLease<Render>> {
    std::iter::from_fn(|| table.lease().ok()).collect()
}

fn host_on<'a>(
    table: &'static SealPool<Render>,
    fonts: &'a flui_painting::FontCollection,
) -> crate::runtime_services::RuntimeHostServices<'a> {
    crate::runtime_services::RuntimeHostServices::new(
        Arc::new(|| {}),
        Arc::new(AtomicBool::new(false)),
        fonts,
        flui_scheduler::ClockSource::Platform,
    )
    .with_render_seals(table)
}

#[test]
fn a_runtime_is_refused_as_render_owners_when_its_table_has_no_seal() {
    static TABLE: SealPool<Render> = SealPool::new();
    let held = hold_every_free_seal(&TABLE);
    let fonts = flui_painting::FontCollection::new();
    let refused = UiRuntime::try_new(test_window(), 1.0, host_on(&TABLE, &fonts))
        .expect_err("no seal is free");
    assert_eq!(
        refused,
        UiRuntimeError::RenderOwners(SealRefused::AllLeased)
    );
    drop(held);
    assert!(
        UiRuntime::try_new(test_window(), 1.0, host_on(&TABLE, &fonts)).is_ok(),
        "a seal that came back builds the runtime"
    );
}

#[test]
fn a_presentation_is_refused_with_its_window_and_the_reason_when_its_table_has_no_seal() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut held = hold_every_free_seal(&TABLE);
    drop(held.pop());
    let fonts = flui_painting::FontCollection::new();
    let ui_runtime = UiRuntime::try_new(test_window(), 1.0, host_on(&TABLE, &fonts))
        .expect("the primary owner takes the one free seal");
    let window: Rc<dyn flui_platform::PlatformWindow> =
        Rc::new(flui_platform::testing::MockWindow::new().focused(false));
    let RefusedAssembly {
        window: returned,
        reason,
    } = ui_runtime
        .presentation_factory()
        .assemble(crate::presentation::PresentationWindow::new(
            Rc::clone(&window),
            None,
        ))
        .expect_err("no seal is left for a second owner");
    assert_eq!(
        reason,
        AssemblyRefusal::RenderOwners(SealRefused::AllLeased)
    );
    assert!(
        Rc::ptr_eq(returned.window(), &window),
        "the refusal hands the untouched window back"
    );
    drop(held);
    assert!(
        ui_runtime.assemble_presentation(returned).is_ok(),
        "a seal that came back builds the presentation"
    );
}

/// A sibling prepared through the owner host, whose runtime's table has no seal left, is refused
/// as `PublicationError::RenderOwners` with its window back: no other publication error stands in
/// for the refusal (ADR-0565 §3).
#[test]
fn a_prepared_sibling_is_refused_as_render_owners_with_its_window_when_its_table_has_no_seal() {
    static TABLE: SealPool<Render> = SealPool::new();
    let mut held = hold_every_free_seal(&TABLE);
    drop(held.pop());
    let fonts = flui_painting::FontCollection::new();
    let ui_runtime = UiRuntime::try_new(test_window(), 1.0, host_on(&TABLE, &fonts))
        .expect("the primary owner takes the one free seal");
    let owner = crate::owner::OwnerHost::new();
    let address = owner
        .publication(owner.prepare_runtime(ui_runtime))
        .expect("the runtime is published")
        .commit();
    let window: Rc<dyn flui_platform::PlatformWindow> =
        Rc::new(flui_platform::testing::MockWindow::new().focused(false));
    let refused = owner
        .prepare_presentation(
            address,
            crate::presentation::PresentationWindow::new(Rc::clone(&window), None),
        )
        .expect_err("no seal is left for the sibling's owner");
    assert_eq!(
        refused.error,
        crate::owner::PublicationError::RenderOwners(SealRefused::AllLeased)
    );
    assert!(
        Rc::ptr_eq(refused.window.window(), &window),
        "the refusal hands the untouched window back"
    );
    drop(held);
}
