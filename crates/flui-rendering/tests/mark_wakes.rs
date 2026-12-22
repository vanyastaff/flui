//! A mark asks the host for a frame, once for all the marks of one change, and not where nothing
//! is marked.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_rendering::RenderUpdateImpact;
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
        (RenderUpdateImpact::COMPOSITING_BITS, 1),
        (RenderUpdateImpact::SEMANTICS, 1),
        (
            RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
            1,
        ),
        (RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS, 1),
        (
            RenderUpdateImpact::LAYOUT
                | RenderUpdateImpact::COMPOSITING_BITS
                | RenderUpdateImpact::SEMANTICS,
            1,
        ),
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
