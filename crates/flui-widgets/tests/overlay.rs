//! Tests for [`Overlay`] / [`OverlayEntry`].
//!
//! # Scenarios
//!
//! Inserting an entry at the top, below and above another entry (singly and
//! in bulk), `rearrange`, the failure and the `maybe` variants of looking up
//! the overlay from a context, changing an entry's opacity before it is part of
//! an overlay, entries not rebuilding when opacity changes or an opaque entry
//! is added (red by design — see below), `Positioned` inside an entry, and
//! removing an entry twice. Expected values are fixed by the documented
//! contract, not by running this code.
//!
//! # Surface
//!
//! [`Overlay`]/[`OverlayEntry`]/[`OverlayHandle`] and the mutation surface
//! (`insert`/`rearrange`/`InsertPosition`, ADR-0076) are public. The entry
//! list is read back through the temporary test-access probe
//! `flui_widgets::__test_access::OverlayProbe` (ADR-0083 §4). The private
//! onstage plan keeps a unit test in `src/overlay/tests.rs`.

// ADR-0027: these tests capture owner-local handles in shared cells. The
// library carries the same lint expectation; an integration test is a
// separate crate, so it is repeated here.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::{ChangeNotifier, ElementId, Listenable, ValueKey};
use flui_view::GlobalKey;
use flui_view::prelude::*;
use flui_view::testing::{Record, Recorder, Recording};
use flui_widgets::__test_access::{OverlayEntryProbe as _, OverlayProbe as _};
use flui_widgets::{
    AnimatedBuilder, InsertPosition, Overlay, OverlayEntry, OverlayHandle, Row, SizedBox,
};

use flui_foundation::inspect::Link;
use flui_protocol::inspect::InspectLevel;
use flui_testing::scenario::Tester;

// ============================================================================
// PROBES
// ============================================================================

/// Counts how many times an entry's builder closure ran.
#[derive(Clone, Default)]
struct Calls(Arc<AtomicUsize>);

impl Calls {
    fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
    fn bump(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// An entry whose builder counts invocations and builds a leaf.
fn counting_entry(calls: &Calls) -> OverlayEntry {
    let calls = calls.clone();
    OverlayEntry::new(move |_ctx| {
        calls.bump();
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
}

/// An entry whose subtree is a [`Recorder`] of a leaf: if
/// the element is reused across a reorder, its state is **not** recreated.
fn recorded_entry(recording: &Recording) -> OverlayEntry {
    let recording = recording.clone();
    OverlayEntry::new(move |_ctx| {
        Recorder::new(SizedBox::new(10.0, 10.0), &recording)
            .into_view()
            .boxed()
    })
}

/// The element of each overlay entry on screen, bottom → top, by the name inspection gives it.
fn layer_elements(t: &mut Tester) -> Vec<String> {
    t.inspect_widget_tree(InspectLevel::Summary)
        .nodes
        .iter()
        .filter(|node| node.kind == "OverlayEntryView")
        .map(|node| node.id.as_str().to_owned())
        .collect()
}

/// The name inspection gives `element`.
fn named(element: ElementId) -> String {
    Link::Element(element.name()).to_string()
}

fn layer_count(t: &mut Tester) -> usize {
    layer_elements(t).len()
}

/// An overlay pre-loaded with `entries`, bottom → top.
fn overlay_with(entries: &[OverlayEntry]) -> (OverlayHandle, Overlay) {
    let handle = OverlayHandle::new();
    handle.insert_all(entries, &InsertPosition::Top);
    let overlay = Overlay::new(handle.clone());
    (handle, overlay)
}

// ============================================================================
// TESTS
// ============================================================================

/// `rearrange` reorders, and the keyed reconciler reuses each layer's element —
/// so subtree state survives the move.
///
/// **This is the load-bearing precondition for not keying entries with a
/// `GlobalKey`.** If it fails, the `GlobalKey` must come back and the lock hazard must be resolved for real.
///
/// Red-check: delete `OverlayEntryView::key`. Reconciliation then matches by
/// index and type, so element ids stay put while the *views* swap — A's element
/// would silently host B's entry, and `did_update_view`'s `debug_assert` fires.
/// ```diff
/// src/overlay/mod.rs
/// -        Some(&self.key)
/// +        None
/// ```
#[test]
pub(crate) fn overlay_rearrange_reorders_and_preserves_entry_state() {
    let (recording_a, recording_b) = (Recording::new(), Recording::new());
    let (entry_a, entry_b) = (recorded_entry(&recording_a), recorded_entry(&recording_b));
    let (handle, overlay) = overlay_with(&[entry_a.clone(), entry_b.clone()]);
    let mut t = Tester::mount(overlay);

    let (element_a, element_b) = (
        entry_a.element_id().expect("A mounted"),
        entry_b.element_id().expect("B mounted"),
    );
    assert_eq!(layer_elements(&mut t), [named(element_a), named(element_b)]);
    assert_eq!(recording_a.count(Record::StateCreated), 1);
    assert_eq!(recording_b.count(Record::StateCreated), 1);

    handle.rearrange(&[entry_b.clone(), entry_a.clone()]);
    t.pump_for(Duration::ZERO);

    assert_eq!(
        handle.entry_ids(),
        vec![entry_b.id(), entry_a.id()],
        "order swapped"
    );
    assert_eq!(
        layer_elements(&mut t),
        [named(element_b), named(element_a)],
        "the same elements moved; they were not recreated in place"
    );
    assert_eq!(
        entry_a.element_id(),
        Some(element_a),
        "A's layer element survived the reorder"
    );
    assert_eq!(
        recording_a.count(Record::StateCreated),
        1,
        "A's subtree state was preserved across the reorder"
    );
    assert_eq!(recording_b.count(Record::StateCreated), 1);
    t.finish();
}

// ============================================================================
// opaque / maintainState / skipCount
// ============================================================================

/// The build loop stops adding onstage children once an opaque
/// entry is reached, and an entry below it without `maintainState` is not added
/// at all — it never enters the view tree.
///
/// Replaces the earlier `overlay_deferred_opaque_builds_every_entry`, which
/// pinned the not-yet-implemented behavior and is red by design now.
#[test]
pub(crate) fn overlay_opaque_top_entry_drops_lower_entries_entirely() {
    let (bottom, top) = (Calls::default(), Calls::default());
    let entry_a = counting_entry(&bottom);
    let entry_b = counting_entry(&top).with_opaque(true);
    let (_handle, overlay) = overlay_with(&[entry_a.clone(), entry_b]);
    let mut t = Tester::mount(overlay);

    assert_eq!(
        (bottom.get(), top.get()),
        (0, 1),
        "the covered entry must not be built at all"
    );
    assert_eq!(layer_count(&mut t), 1);
    assert!(
        !entry_a.is_mounted(),
        "a covered entry without maintain_state has no mounted subtree"
    );
    t.finish();
}

// ============================================================================
// ADR-0021 S8 — `Positioned` inside an overlay entry
// ============================================================================

// ============================================================================
// ADR-0076 — `Overlay::of` / `Overlay::maybe_of`
// ============================================================================

// ============================================================================
// Two elements over one handle
// ============================================================================

/// An overlay element that mounts while an older one still serves the same
/// handle takes the handle over when the older one leaves: its entries are
/// built in the frame the older one leaves, and an insertion after the
/// hand-over reaches it.
///
/// A global key moved out of the tree keeps the old element alive until the
/// end of the frame, after the new element mounted, which is the order a
/// layout that drops a keyed wrapper around an app's navigator produces.
#[test]
pub(crate) fn overlay_mounted_beside_a_leaving_one_takes_its_handle_over() {
    let (first, second) = (Calls::default(), Calls::default());
    let entry = counting_entry(&first);
    let (handle, overlay) = overlay_with(std::slice::from_ref(&entry));
    let wrapped = Rc::new(Cell::new(true));
    let toggle = Rc::new(ChangeNotifier::new());
    let root = {
        let (wrapped, key) = (Rc::clone(&wrapped), GlobalKey::<()>::new());
        AnimatedBuilder::new(Rc::clone(&toggle) as Rc<dyn Listenable>, move || {
            if wrapped.get() {
                KeyedChild {
                    key: key.clone(),
                    child: overlay.clone().boxed(),
                }
                .boxed()
            } else {
                overlay.clone().boxed()
            }
        })
    };
    let mut t = Tester::mount(root);
    assert_eq!(first.get(), 1);

    wrapped.set(false);
    toggle.notify_listeners();
    t.pump_for(Duration::ZERO);
    assert!(
        entry.is_mounted(),
        "the new element builds the handle's entries in the frame the old one leaves"
    );
    assert!(
        first.get() >= 2,
        "the entry was built again under the new element"
    );

    handle.insert(&counting_entry(&second), &InsertPosition::Top);
    t.pump_for(Duration::ZERO);
    assert_eq!(second.get(), 1, "an insertion after the hand-over is built");
    t.finish();
}

/// Its child, under a global key.
#[derive(Clone, StatelessView)]
struct KeyedChild {
    #[view(key)]
    key: GlobalKey<()>,
    child: BoxedView,
}

impl StatelessView for KeyedChild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}

/// Of three overlays mounted over one handle, the first serves it and the
/// other two wait. When the third and then the first leave, the second
/// serves the handle; when it leaves too, the handle reports unmounted.
#[test]
pub(crate) fn overlay_waiters_take_the_handle_over_and_withdraw_on_leaving() {
    let calls = Calls::default();
    let entry = counting_entry(&calls);
    let (handle, overlay) = overlay_with(std::slice::from_ref(&entry));
    let shown = Rc::new(Cell::new([true, true, true]));
    let toggle = Rc::new(ChangeNotifier::new());
    let root = {
        let shown = Rc::clone(&shown);
        AnimatedBuilder::new(Rc::clone(&toggle) as Rc<dyn Listenable>, move || {
            let children: Vec<BoxedView> = (0_u32..3)
                .filter(|&index| shown.get()[index as usize])
                .map(|index| {
                    Slot {
                        key: ValueKey::new(index),
                        child: SizedBox::new(10.0, 10.0).child(overlay.clone()).boxed(),
                    }
                    .boxed()
                })
                .collect();
            Row::new(children)
        })
    };
    let mut t = Tester::mount(root);
    let first_owner = entry
        .element_id()
        .expect("the first overlay builds the entry");

    for shown_now in [[true, true, false], [false, true, false]] {
        shown.set(shown_now);
        toggle.notify_listeners();
        t.pump_for(Duration::ZERO);
    }
    assert!(handle.is_mounted(), "the second overlay serves the handle");
    let second_owner = entry
        .element_id()
        .expect("the second overlay builds the entry");
    assert_ne!(second_owner, first_owner);

    shown.set([false, false, false]);
    toggle.notify_listeners();
    t.pump_for(Duration::ZERO);
    assert!(
        !handle.is_mounted(),
        "with every overlay gone, nothing serves the handle"
    );
    t.finish();
}

/// Its child, under a value key.
#[derive(Clone, StatelessView)]
struct Slot {
    #[view(key)]
    key: ValueKey<u32>,
    child: BoxedView,
}

impl StatelessView for Slot {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}
