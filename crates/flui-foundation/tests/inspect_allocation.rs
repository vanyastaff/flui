//! What the crate promises about allocation: describing a node allocates only if its sink
//! does (ADR-0242 §1), and a notifier is one allocation with one more per listener.
//!
//! A counting sink walks a derived description with every field kind, a sequence and an
//! untyped field, under the counting `#[global_allocator]`. That allocator is process-wide,
//! which is why this file is a test target of its own rather than a module of
//! `tests/main.rs`. Counters are per-thread, so libtest's other threads add nothing to the
//! measured window, and the snapshot sink is the positive control.

use std::hint::black_box;
use std::time::Duration;

use flui_foundation::RenderId;
use flui_foundation::geometry::{EdgeInsets, Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{
    Field, Fields, Inspect, InspectId, InspectTree, Links, Meta, NodeView, Rgba, Seq, Sink,
    SnapshotQuery, Value, snapshot,
};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// What this thread has allocated so far, a `realloc` counted as one.
fn allocations() -> u64 {
    HeapCounts::now().allocations
}

#[derive(Debug)]
struct Opaque;

#[derive(Inspect)]
enum Fit {
    Cover,
}

#[derive(Inspect)]
struct Everything {
    flag: bool,
    count: i32,
    index: usize,
    #[inspect(unit = fraction, default = 1.0)]
    opacity: f64,
    label: String,
    fit: Fit,
    #[inspect(unit = logical_px)]
    size: Size,
    offset: Offset,
    rect: Rect,
    tint: Rgba,
    #[inspect(default)]
    padding: EdgeInsets,
    transform: Matrix4,
    delay: Duration,
    target: RenderId,
    missing: Option<u8>,
    stops: Vec<f64>,
    #[inspect(debug)]
    opaque: Opaque,
}

/// Counts what it receives and touches every value, keeping nothing.
#[derive(Default)]
struct Counting {
    fields: usize,
    items: usize,
}

impl Sink for Counting {
    fn field(&mut self, field: Field<'_>) {
        black_box(field.value);
        black_box(field.meta);
        self.fields += 1;
    }

    fn seq(&mut self, _: &'static str, meta: Meta<'_>, items: &dyn Seq) {
        black_box(meta);
        items.each(&mut |item| {
            black_box(item);
            self.items += 1;
        });
        self.fields += 1;
    }
}

fn everything() -> Everything {
    Everything {
        flag: true,
        count: -3,
        index: 7,
        opacity: 0.5,
        label: "Save".to_owned(),
        fit: Fit::Cover,
        size: Size::new(360.0, 48.0),
        offset: Offset::new(8.0, 8.0),
        rect: Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        tint: Rgba::new(1.0, 0.0, 0.0, 1.0),
        padding: EdgeInsets::all(4.0),
        transform: Matrix4::translation(1.0, 2.0, 0.0),
        delay: Duration::from_millis(16),
        target: RenderId::fixture(3, flui_foundation::generation::Count::FIRST),
        missing: None,
        stops: vec![0.0, 0.5, 1.0],
        opaque: Opaque,
    }
}

#[test]
fn a_counting_sink_walks_a_description_without_allocating() {
    let object = everything();
    let mut sink = Counting::default();
    let before = allocations();
    for _ in 0..100 {
        object.inspect(&mut Fields::new(black_box(&mut sink)));
        black_box(object.kind());
    }
    let allocated = allocations() - before;
    assert_eq!(
        (sink.fields, sink.items),
        (1_700, 300),
        "every field and sequence item reached the sink"
    );
    assert_eq!(allocated, 0, "describing allocated {allocated} times");
}

struct One(Everything);

impl InspectTree for One {
    type Node = Everything;

    fn root(&self) -> Option<InspectId> {
        Some(RenderId::fixture(1, flui_foundation::generation::Count::FIRST).into())
    }

    fn node(&self, _: InspectId) -> Option<NodeView<'_, Everything>> {
        Some(NodeView {
            object: &self.0,
            rect: None,
            links: Links::default(),
        })
    }

    fn children(&self, _: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        core::iter::empty()
    }
}

#[test]
fn the_snapshot_sink_is_where_allocation_happens() {
    let tree = One(everything());
    let before = allocations();
    let node = snapshot(&tree, SnapshotQuery::default()).expect("one node");
    assert!(
        allocations() > before,
        "the owned snapshot allocates, so the counter sees this thread's allocations"
    );
    assert_eq!(node.fields.len(), 17);
    assert_eq!(node.get::<f64>("opacity"), Ok(0.5));
    assert_eq!(node.debug_fields, 1);
    let _ = Value::None;
}

/// A channel allocates its shared storage with its first listener, so one nobody listens to,
/// notifies without an observer or disposes costs nothing; and a listener that takes no
/// argument is registered as it was given: the channel holds the caller's closure itself, with
/// no envelope around it.
/// The channel holds one registration inline, so its list reaches the heap with the second. A
/// delivery to a few listeners shares their closures and allocates nothing.
#[test]
fn a_notifier_allocates_with_its_first_listener_and_a_plain_listener_none() {
    use flui_foundation::ListenerCallback;
    use flui_foundation::Notifier;
    use std::rc::Rc;

    let before = allocations();
    let unheard = black_box(Notifier::<()>::new());
    unheard.notify(&());
    unheard.dispose();
    assert!(
        unheard.is_disposed(),
        "the disposal is kept without storage"
    );
    assert_eq!(
        allocations() - before,
        0,
        "a notifier nobody listens to allocates nothing"
    );
    drop(unheard);

    let notifier = black_box(Notifier::<()>::new());
    let first: ListenerCallback = Rc::new(|| {});
    let second: ListenerCallback = Rc::new(|| {});
    let before = allocations();
    let first = black_box(notifier.listen(first));
    assert_eq!(
        allocations() - before,
        1,
        "the first listener makes the storage and is held inline, as it was given"
    );
    let before = allocations();
    let second = black_box(notifier.listen(second));
    assert_eq!(
        allocations() - before,
        1,
        "the second listener moves the list to the heap and allocates nothing else"
    );
    let before = allocations();
    notifier.notify(&());
    assert_eq!(
        allocations() - before,
        0,
        "a delivery's snapshot shares the closures"
    );
    drop((first, second));
}

/// Recovery-aware plain relays on `ChangeNotifier` and `SharedListenable` store the caller's
/// `ListenerObserver` directly (`CallbackKind::PlainRelay`) without allocating an adapter closure.
#[test]
fn a_plain_relay_registers_without_allocating_an_adapter_closure() {
    use flui_foundation::{ChangeNotifier, Listenable, ListenerObserver, SharedListenable};
    use std::cell::Cell;
    use std::rc::Rc;

    let hosted = SharedListenable::new(Cell::new(0_u32));
    let relay: ListenerObserver = Rc::new(|_| {});
    let before = allocations();
    let sub = black_box(hosted.listen_with_recovery(relay));
    assert_eq!(
        allocations() - before,
        0,
        "SharedListenable holds its first plain relay inline without an adapter allocation"
    );
    drop(sub);

    let notifier = black_box(ChangeNotifier::new());
    let r1: ListenerObserver = Rc::new(|_| {});
    let r2: ListenerObserver = Rc::new(|_| {});
    let r3: ListenerObserver = Rc::new(|_| {});
    let before = allocations();
    let s1 = black_box(notifier.listen_with_recovery(r1));
    assert_eq!(
        allocations() - before,
        1,
        "first relay allocates only ListenerStorage (no adapter Rc)"
    );
    let before = allocations();
    let s2 = black_box(notifier.listen_with_recovery(r2));
    assert_eq!(
        allocations() - before,
        1,
        "second relay spills the inline slot (no adapter Rc)"
    );
    let before = allocations();
    let id3 = black_box(notifier.add_with_recovery(r3));
    assert!(
        allocations() - before <= 1,
        "add_with_recovery registers without an adapter closure"
    );
    drop(notifier.take_listener(id3));
    drop((s1, s2));
}
