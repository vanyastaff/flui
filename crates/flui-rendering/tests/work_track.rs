//! A pipeline owner writes each layout and each paint into the time line a perf span keeps of its
//! window (ADR-0603 §2).

use std::rc::Rc;

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::work_track::{Subject, WorkEvent, WorkKind, WorkTrack};
use flui_objects::RenderPadding;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    constraints::BoxConstraints,
    protocol::BoxProtocol,
    testing::{FrameRun, Probe as _, RenderTester, box_node},
    traits::{HitTestOutcome, RenderObject},
};

/// A leaf of 40 by 40 whose layout panics while `panics` is set.
#[derive(Debug)]
struct Leaf {
    panics: bool,
}

impl flui_foundation::inspect::Inspect for Leaf {
    fn kind(&self) -> &'static str {
        "TrackedLeaf"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderObject<BoxProtocol> for Leaf {
    fn perform_layout_raw(
        &mut self,
        _ctx: &mut <BoxProtocol as flui_rendering::protocol::Protocol>::ErasedLayoutContext<'_>,
    ) -> flui_rendering::error::RenderResult<Size> {
        assert!(!self.panics, "a layout that panics");
        Ok(Size::new(40.0, 40.0))
    }

    fn paint_raw(
        &self,
        _recorder: &mut flui_rendering::context::FragmentRecorder,
        _text: flui_rendering::TextSource<'_>,
        _child_count: usize,
        _size: Size,
    ) {
    }

    fn hit_test_raw(
        &self,
        _position: Offset,
        _child_count: usize,
        _size: Size,
        _hit_child: &mut dyn FnMut(usize, Option<Offset>, Option<Matrix4>) -> bool,
    ) -> HitTestOutcome {
        HitTestOutcome::miss()
    }
}

/// `RenderPadding → RenderPadding → Leaf`, after its first frame.
fn mounted() -> FrameRun {
    RenderTester::mount(
        box_node(Mounted::new(RenderPadding::all(5.0))).child(
            box_node(Mounted::new(RenderPadding::all(5.0)))
                .label("inner")
                .child(box_node(Leaf { panics: false }).label("leaf")),
        ),
    )
    .with_constraints(BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
    .run_frame()
}

/// A track `run`'s owner writes into.
fn track(run: &mut FrameRun) -> Rc<WorkTrack> {
    let track = Rc::new(WorkTrack::new(0));
    run.owner_mut().track_work(&track);
    track
}

/// The events of `kind` that `track` wrote since its last segment, each with its subject.
fn segment(track: &WorkTrack, kind: WorkKind) -> Vec<(WorkEvent, Subject)> {
    track.end_segment(None);
    let subjects = track.read_subjects(0, usize::MAX);
    let read = track.read_work(0, usize::MAX, usize::MAX);
    let last = read.entries.last().expect("a segment has an entry");
    last.events
        .iter()
        .filter(|event| event.kind() == kind)
        .map(|event| (*event, subjects[event.subject().index() as usize]))
        .collect()
}

/// A parent's event is written after its children's, holds their time and says the nesting.
#[test]
fn a_parents_layout_event_spans_its_childrens() {
    let mut run = mounted();
    let track = track(&mut run);
    let leaf = run.id("leaf");
    // The layout of a leaf whose size stays ends at it: each asks for its own.
    for id in [run.root(), run.id("inner"), leaf] {
        run.owner_mut().mark_needs_layout(id);
    }
    run.pump();

    let layouts = segment(&track, WorkKind::Layout);
    let shape: Vec<_> = layouts
        .iter()
        .map(|(event, subject)| (subject.name, event.depth()))
        .collect();
    assert_eq!(
        shape,
        [
            ("TrackedLeaf", 3),
            ("RenderPadding", 2),
            ("RenderPadding", 1),
            ("layout pass", 0),
        ],
        "the pass came down from the root and wrote each layout as it ended"
    );
    let [(leaf, _), (inner, _), (outer, _), (pass, _)] = layouts.as_slice() else {
        unreachable!("three layouts and their pass");
    };
    assert!(outer.began_us() <= inner.began_us() && inner.began_us() <= leaf.began_us());
    assert!(pass.spent_100ns() >= outer.spent_100ns());
    assert!(outer.spent_100ns() >= inner.spent_100ns());
    assert!(inner.spent_100ns() >= leaf.spent_100ns());
    assert_eq!(
        inner.subject(),
        outer.subject(),
        "one kind of render object is one subject"
    );
}

/// A layout that panics took time too: its event is written by the unwind.
#[test]
fn a_layout_that_panics_writes_its_event() {
    let mut run = mounted();
    let track = track(&mut run);
    let leaf = run.id("leaf");
    run.update::<Leaf>(leaf, |leaf| leaf.panics = true);
    let _ = run.try_pump();

    let layouts = segment(&track, WorkKind::Layout);
    assert!(
        layouts
            .iter()
            .any(|(event, subject)| subject.name == "TrackedLeaf" && event.depth() == 3),
        "{layouts:?}"
    );
    // The walk's nesting is whole again: the next frame's root is at the top.
    run.update::<Leaf>(leaf, |leaf| leaf.panics = false);
    run.pump();
    let layouts = segment(&track, WorkKind::Layout);
    assert_eq!(layouts.last().map(|(event, _)| event.depth()), Some(0));
}

/// Each node a frame paints writes one event for its own content.
#[test]
fn a_paint_writes_its_event() {
    let mut run = mounted();
    let track = track(&mut run);
    let leaf = run.id("leaf");
    run.mark_needs_paint(leaf);
    run.pump();

    let paints = segment(&track, WorkKind::Paint);
    assert!(
        paints
            .iter()
            .any(|(_, subject)| subject.name == "TrackedLeaf"),
        "{paints:?}"
    );
    assert_eq!(
        segment(&track, WorkKind::Layout).len(),
        0,
        "nothing was laid out, and nothing says it was"
    );
}

/// Each pass over the tree is one event around those of its nodes, and a pass that finds nothing to
/// do writes none.
///
/// Red-check: write the pass of semantics whether or not anything is marked.
/// ```diff
/// src/pipeline/owner/semantics.rs
/// -        let track = assembles.then(|| self.work_track.upgrade()).flatten();
/// +        let track = self.work_track.upgrade();
/// ```
#[test]
fn a_pass_is_one_event_around_its_nodes() {
    let mut run = mounted();
    run.owner_mut().set_semantics_enabled(true);
    run.pump();
    let track = track(&mut run);
    let passes = |track: &WorkTrack| -> Vec<(WorkKind, &'static str)> {
        track.end_segment(None);
        let subjects = track.read_subjects(0, usize::MAX);
        let read = track.read_work(0, usize::MAX, usize::MAX);
        let last = read.entries.last().expect("a segment has an entry");
        last.events
            .iter()
            .filter(|event| event.depth() == 0)
            .map(|event| {
                (
                    event.kind(),
                    subjects[event.subject().index() as usize].name,
                )
            })
            .collect()
    };

    let leaf = run.id("leaf");
    run.update::<Leaf>(leaf, |_| {});
    run.pump();
    assert_eq!(
        passes(&track),
        [
            (WorkKind::Layout, "layout pass"),
            (WorkKind::Paint, "paint pass"),
            (WorkKind::Semantics, "semantics"),
        ]
    );
    run.pump();
    assert_eq!(
        passes(&track),
        [],
        "a frame with nothing marked does nothing"
    );
}

/// A measurement that ended writes nothing more: the owner holds the track weakly.
#[test]
fn owners_with_no_track_held_write_nothing() {
    let mut run = mounted();
    let held = track(&mut run);
    let weak = Rc::downgrade(&held);
    drop(held);
    let leaf = run.id("leaf");
    run.update::<Leaf>(leaf, |_| {});
    run.pump();
    assert!(weak.upgrade().is_none(), "the owner kept no strong handle");
}

/// A child the clips around it hide is walked by a paint that only measures how far it reaches
/// (ADR-0490): its paint code runs, and nothing of it is drawn, so the time line has no paint of
/// it. Its layout is there as any other's.
#[test]
fn a_paint_that_only_measures_writes_no_event() {
    use crate::paint_reach::{STRIPS, Stage, Window};

    let mut stage = Stage::plain(Window::new());
    let track = Rc::new(WorkTrack::new(0));
    stage.owner.track_work(&track);
    let drawn = stage.frame().len();
    assert!(
        (1..STRIPS).contains(&drawn),
        "the window shows some strips and hides the rest: {drawn}"
    );
    assert_eq!(
        stage.paints(),
        vec![1; STRIPS],
        "the paint code of every strip ran, to draw it or to measure it"
    );

    track.end_segment(None);
    let subjects = track.read_subjects(0, usize::MAX);
    let read = track.read_work(0, usize::MAX, usize::MAX);
    let strips = |kind: WorkKind| {
        read.entries[0]
            .events
            .iter()
            .filter(|event| event.kind() == kind)
            .filter(|event| subjects[event.subject().index() as usize].name == "Strip")
            .count()
    };
    assert_eq!(strips(WorkKind::Layout), STRIPS);
    assert_eq!(strips(WorkKind::Paint), drawn);
}
