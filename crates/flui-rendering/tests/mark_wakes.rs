//! A mark asks the host for a frame, once for all the marks of one change, and not where nothing
//! is marked.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_rendering::RenderUpdateImpact;
use flui_rendering::pipeline::LocalRenderNode;
use flui_rendering::testing::{FrameRun, Probe};

use crate::kept_semantics::{leaf, page};

/// How often `change` woke the host of a run with nothing left to do.
fn wakes(run: &mut FrameRun, change: impl FnOnce(&mut FrameRun)) -> usize {
    run.pump();
    let woken = Arc::new(AtomicUsize::new(0));
    let wakes = Arc::clone(&woken);
    run.owner_mut().set_on_need_visual_update(move || {
        wakes.fetch_add(1, Ordering::Relaxed);
    });
    change(run);
    run.owner_mut().set_on_need_visual_update(|| {});
    woken.load(Ordering::Relaxed)
}

#[test]
fn a_change_wakes_the_host_once_for_all_its_marks() {
    let mut run = page([leaf("leaf")]);
    let id = run.id("leaf");
    for (impact, woken) in [
        (RenderUpdateImpact::NONE, 0),
        (RenderUpdateImpact::PAINT, 1),
        (RenderUpdateImpact::LAYOUT, 1),
        (RenderUpdateImpact::SEMANTICS, 1),
        (
            RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
            1,
        ),
        (RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS, 1),
    ] {
        let count = wakes(&mut run, |run| {
            run.owner_mut().apply_render_update_impact(id, impact);
        });
        assert_eq!(count, woken, "{impact:?}");
    }
    assert_eq!(
        wakes(&mut run, |run| run.owner_mut().mark_needs_layout(id)),
        1
    );
    assert_eq!(
        wakes(&mut run, |run| run.owner_mut().mark_needs_semantics(id)),
        1
    );
}

#[test]
fn a_semantics_mark_with_nothing_to_describe_wakes_no_one() {
    let mut run = page([leaf("leaf")]);
    let id = run.id("leaf");
    run.owner_mut().set_semantics_enabled(false);
    assert_eq!(
        wakes(&mut run, |run| run.owner_mut().mark_needs_semantics(id)),
        0
    );
    run.owner_mut().set_semantics_enabled(true);
    run.owner_mut().remove_render_object(id);
    assert_eq!(
        wakes(&mut run, |run| run.owner_mut().mark_needs_semantics(id)),
        0
    );
}

/// A mark made while the wake of another runs rides that frame, whichever node it is of, so a source
/// that changes at each wake asks once. A wake that failed is asked for again by the next mark.
#[test]
fn a_mark_made_by_a_wake_asks_for_no_second_frame() {
    let mut run = page([leaf("first"), leaf("second")]);
    let [first, second] = ["first", "second"].map(|label| {
        let id = run.id(label);
        run.owner()
            .local_render_invalidation_handle(id)
            .expect("the node is attached")
            .node()
    });
    run.pump();
    let woken = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&woken);
    let fails = Arc::new(AtomicBool::new(false));
    let failing = Arc::clone(&fails);
    LATE.set(Some(second));
    run.owner_mut().set_on_need_visual_update(move || {
        // Bounded, so that a regression fails by the count and not by the stack.
        if counted.fetch_add(1, Ordering::Relaxed) < 9 {
            LATE.with_borrow(|late| {
                mark(
                    late.as_ref().expect("set above"),
                    RenderUpdateImpact::SEMANTICS,
                );
            });
        }
        assert!(!failing.load(Ordering::Relaxed), "no frame");
    });
    mark(&first, RenderUpdateImpact::PAINT);
    assert_eq!(woken.load(Ordering::Relaxed), 1);
    run.owner_mut().drain_pending_dirty();
    assert_ne!(run.owner().queued_for_paint(), []);
    assert_ne!(run.owner().queued_for_semantics(), []);

    woken.store(9, Ordering::Relaxed);
    fails.store(true, Ordering::Relaxed);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        mark(&first, RenderUpdateImpact::PAINT);
    }));
    assert!(failed.is_err());
    fails.store(false, Ordering::Relaxed);
    mark(&first, RenderUpdateImpact::PAINT);
    assert_eq!(woken.load(Ordering::Relaxed), 11);
    LATE.set(None);
}

thread_local! {
    static LATE: RefCell<Option<LocalRenderNode>> = const { RefCell::new(None) };
}

fn mark(node: &LocalRenderNode, impact: RenderUpdateImpact) {
    let handle = node.handle().expect("the node is attached");
    handle.request_update(impact).expect("the owner is there");
}
