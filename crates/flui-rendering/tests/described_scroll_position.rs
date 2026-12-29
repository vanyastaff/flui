//! A node that describes a scroll position is published with the position of the frame, whoever
//! changed it. What layout changes there is not seen from the node: its own layout did not run, and
//! the position's listeners hear of it after the frame. The position marks the node itself.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_foundation::{Subscription, inspect::Inspect};
use flui_objects::RenderConstrainedBox;
use flui_rendering::layout::Mounted;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::BoxLayoutContext,
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    testing::{FrameRun, Probe, RenderTester, box_node, update_render_object},
    traits::RenderBox,
    view::{OffsetWriteCause, ScrollPosition, ViewportLayout, ViewportOffset},
};
use flui_scheduler::__runtime::DriveFrame as _;
use flui_scheduler::{OwnerFrame, PostFrameHandle, UpdateScheduler};
use flui_semantics::SemanticsConfiguration;

use crate::semantics_assembly::{SemanticsContainer, constraints};

/// Describes a position as a scroll view's node does.
#[derive(Debug)]
struct ScrollNode {
    position: ScrollPosition,
    marks: Option<Subscription>,
    has_child: bool,
}

impl Inspect for ScrollNode {
    fn kind(&self) -> &'static str {
        "ScrollNode"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for ScrollNode {
    type Arity = flui_foundation::Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.marks = Some(self.position.invalidate_semantics_of(handle));
    }

    fn detach(&mut self) {
        self.marks = None;
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_scroll_position(self.position.pixels());
        config.set_scroll_extent_max(self.position.max_scroll_extent());
    }
}

/// What a layout does with its position.
#[derive(Debug, Clone, Copy)]
enum Commit {
    /// As a viewport does: a proposal, accepted when the children are laid out.
    Proposal {
        max: f64,
        correction: f64,
    },
    /// Straight into the position.
    Extents {
        max: f64,
    },
    Correction(f64),
}

/// Commits to its position in layout, and never changes its size.
#[derive(Debug)]
struct Viewport {
    position: ScrollPosition,
    commit: Commit,
}

impl Inspect for Viewport {
    fn kind(&self) -> &'static str {
        "Viewport"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Viewport {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        match self.commit {
            Commit::Proposal { max, correction } => {
                let mut layout = self.position.begin_layout();
                layout.apply_content_dimensions(0.0, max);
                layout.correct_by(correction);
                self.position.accept_layout(layout)?;
            }
            Commit::Extents { max } => {
                self.position.apply_content_dimensions(0.0, max);
            }
            Commit::Correction(by) => self.position.correct_by(by),
        }
        Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
    }
}

fn scrolled(position: &ScrollPosition) -> FrameRun {
    let node = ScrollNode {
        position: position.clone(),
        marks: None,
        has_child: false,
    };
    let viewport = Viewport {
        position: position.clone(),
        commit: Commit::Extents { max: 100.0 },
    };
    RenderTester::mount(
        box_node(SemanticsContainer::default().with_boundary())
            .child(
                box_node(node)
                    .label("node")
                    // Tight, so that the viewport lays out and nothing above it does.
                    .child(
                        box_node(Mounted::new(RenderConstrainedBox::new(
                            BoxConstraints::tight(Size::new(10.0, 10.0)),
                        )))
                        .child(box_node(viewport).label("viewport")),
                    ),
            )
            .child(box_node(SemanticsContainer::default().with_boundary())),
    )
    .with_constraints(constraints())
    .with_semantics_enabled()
    .run_frame()
}

/// The offset and the farthest offset the scroll node was published with.
#[track_caller]
fn published(run: &FrameRun) -> (Option<f64>, Option<f64>) {
    let tree = run
        .owner()
        .semantics_owner()
        .expect("semantics is enabled")
        .tree();
    let node = tree
        .find_by_accessibility_id(run.id("node").into())
        .and_then(|id| tree.get(id))
        .expect("the scroll node is published");
    (
        node.config().scroll_position(),
        node.config().scroll_extent_max(),
    )
}

#[test]
fn what_a_layout_commits_to_a_position_is_published_in_its_frame() {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = scrolled(&position);
    writer.set_pixels(40.0, OffsetWriteCause::UserInput);
    run.pump();
    assert_eq!(published(&run), (Some(40.0), Some(100.0)));

    for (commit, expected) in [
        (Commit::Extents { max: 300.0 }, (40.0, 300.0)),
        (Commit::Correction(20.0), (60.0, 300.0)),
        (
            Commit::Proposal {
                max: 500.0,
                correction: 10.0,
            },
            (70.0, 500.0),
        ),
    ] {
        let viewport = run.id("viewport");
        update_render_object::<Viewport>(run.owner_mut(), viewport, |viewport| {
            viewport.commit = commit;
            RenderUpdateImpact::LAYOUT
        });
        run.pump();
        assert_eq!(
            published(&run),
            (Some(expected.0), Some(expected.1)),
            "{commit:?}"
        );
    }
}

#[test]
fn a_write_is_published_though_a_listener_of_it_panics() {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = scrolled(&position);
    let _failing = position
        .listenable()
        .listen(Rc::new(|| panic!("listener failure")));

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        writer.set_pixels(40.0, OffsetWriteCause::UserInput);
    }));
    assert!(failure.is_err(), "the listener's panic is the caller's");
    run.pump();
    assert_eq!(published(&run), (Some(40.0), Some(100.0)));
}

/// The mark wakes the host, which can fail. The listeners still hear of the extents, after the
/// frame: no later layout proposes the same ones again.
#[test]
fn listeners_hear_of_extents_whose_mark_failed_to_wake_the_host() {
    let mut position = ScrollPosition::fixed(0.0);
    let mut run = scrolled(&position);
    let scheduler = UpdateScheduler::new();
    position.set_flush_handle(PostFrameHandle::new(&scheduler));
    let heard = Rc::new(Cell::new(0));
    let hears = Rc::clone(&heard);
    let _listening = position
        .listenable()
        .listen(Rc::new(move || hears.set(hears.get() + 1)));

    run.owner_mut()
        .set_on_need_visual_update(|| panic!("the host failed to wake"));
    let failure = flui_foundation::panic::catch(|| position.apply_content_dimensions(0.0, 700.0));
    assert!(failure.is_err(), "the host's panic is the caller's");
    assert_eq!(heard.get(), 0, "not before the frame is over");

    OwnerFrame::try_new(&scheduler)
        .expect("the scheduler has no live owner frame")
        .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
        .expect("live owner frame");
    assert_eq!(heard.get(), 1);

    run.owner_mut().set_on_need_visual_update(|| {});
    run.pump();
    assert_eq!(published(&run), (Some(0.0), Some(700.0)));
}

/// A viewport may change its size and leave the extents as they were.
#[test]
fn listeners_hear_of_a_viewport_that_changed_its_size_alone() {
    let mut position = ScrollPosition::fixed(0.0);
    let _run = scrolled(&position);
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    position.set_flush_handle(PostFrameHandle::new(&scheduler));
    let heard = Rc::new(Cell::new(0));
    let hears = Rc::clone(&heard);
    let _listening = position
        .listenable()
        .listen(Rc::new(move || hears.set(hears.get() + 1)));
    for (dimension, times) in [(50.0, 1), (50.0, 1), (60.0, 2)] {
        position.apply_viewport_dimension(dimension);
        frame
            .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
            .expect("live owner frame");
        assert_eq!(heard.get(), times, "a viewport of {dimension}");
    }
}

/// A write tells the nodes that describe the position first. Their mark can
/// fail to wake the host, and the listeners, which lay out what scrolled, hear
/// of the pixels all the same.
#[test]
fn listeners_hear_of_a_write_whose_mark_failed_to_wake_the_host() {
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut run = scrolled(&position);
    let heard = Rc::new(Cell::new([0, 0]));
    let counts = |index: usize| -> Rc<dyn Fn()> {
        let heard = Rc::clone(&heard);
        Rc::new(move || {
            let mut counts = heard.get();
            counts[index] += 1;
            heard.set(counts);
        })
    };
    let _listening = position.listenable().listen(counts(0));
    ViewportOffset::add_listener(&position, counts(1));

    run.owner_mut()
        .set_on_need_visual_update(|| panic!("the host failed to wake"));
    let failure = flui_foundation::panic::catch(|| {
        writer.set_pixels(40.0, OffsetWriteCause::UserInput);
    });
    assert!(failure.is_err(), "the host's panic is the caller's");
    assert_eq!(heard.get(), [1, 1]);
}

/// The viewport that reported its extents has laid out under them, so the flush after the frame
/// tells the listeners of the position and not the viewport, which would lay out again for
/// nothing. A viewport that told its own length and held its content's extent back, as one over
/// a builder still being built does, is owed the layout that tells the rest.
#[test]
fn a_viewport_is_told_of_its_extents_only_while_it_owes_the_contents() {
    let mut position = ScrollPosition::fixed(0.0);
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    position.set_flush_handle(PostFrameHandle::new(&scheduler));
    let heard = Rc::new(Cell::new((0, 0)));
    let listener = Rc::clone(&heard);
    let _listening = position.listenable().listen(Rc::new(move || {
        let (listeners, viewports) = listener.get();
        listener.set((listeners + 1, viewports));
    }));
    let viewport = Rc::clone(&heard);
    ViewportOffset::add_listener(
        &position,
        Rc::new(move || {
            let (listeners, viewports) = viewport.get();
            viewport.set((listeners, viewports + 1));
        }),
    );

    type Layout = fn(&mut ScrollPosition);
    let steps: [(&str, Layout, (i32, i32)); 5] = [
        (
            "a whole layout",
            |position| {
                let mut layout = position.begin_layout();
                layout.apply_viewport_dimension(50.0);
                layout.apply_content_dimensions(0.0, 100.0);
                position.accept_layout(layout).expect("nothing wrote it");
            },
            (1, 0),
        ),
        (
            "a resize that holds the content back",
            |position| {
                let mut layout = position.begin_layout();
                layout.apply_viewport_dimension(60.0);
                position.accept_layout(layout).expect("nothing wrote it");
            },
            (2, 1),
        ),
        (
            "the layout it owed, over the same content",
            |position| {
                let mut layout = position.begin_layout();
                layout.apply_viewport_dimension(60.0);
                layout.apply_content_dimensions(0.0, 100.0);
                position.accept_layout(layout).expect("nothing wrote it");
            },
            (2, 1),
        ),
        (
            "a content that grew",
            |position| {
                position.apply_content_dimensions(0.0, 200.0);
            },
            (3, 1),
        ),
        (
            "a content that shrank under the offset",
            |position| {
                position.correct_by(150.0);
                position.apply_content_dimensions(0.0, 100.0);
            },
            (4, 1),
        ),
    ];
    for (name, layout, expected) in steps {
        layout(&mut position);
        frame
            .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
            .expect("live owner frame");
        assert_eq!(heard.get(), expected, "{name}: (listeners, viewports)");
    }
}

/// The owner says the same content by another offset: the node and the viewport learn of it at
/// once, and the listeners, which would take it for a scroll, only of the new extent.
#[test]
fn an_offset_said_anew_is_published_and_heard_only_as_an_extent() {
    let (position, writer) = ScrollPosition::with_writer(40.0);
    let mut run = scrolled(&position);
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    position.set_flush_handle(PostFrameHandle::new(&scheduler));
    let heard = Rc::new(Cell::new(0));
    let hears = Rc::clone(&heard);
    let _listening = position
        .listenable()
        .listen(Rc::new(move || hears.set(hears.get() + 1)));
    let marked = Rc::new(Cell::new(0));
    let marks = Rc::clone(&marked);
    position.add_listener(Rc::new(move || marks.set(marks.get() + 1)));
    let turn = || {
        frame
            .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
            .expect("live owner frame");
    };

    writer.restate(50.0, 100.0);
    assert_eq!(marked.get(), 1, "the viewport lays out");
    turn();
    assert_eq!(heard.get(), 0, "nothing scrolled");
    run.pump();
    assert_eq!(published(&run), (Some(50.0), Some(100.0)));

    // An offset pulled past the end stays there until it is laid out.
    writer.restate(130.0, 125.0);
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (130.0, 125.0)
    );
    assert_eq!(heard.get(), 0, "not before the frame is over");
    turn();
    assert_eq!(heard.get(), 1, "of the extent");

    writer.restate(f64::NAN, 10.0);
    writer.restate(1.0, -1.0);
    writer.restate(1.0, f64::INFINITY);
    assert_eq!(
        (position.pixels(), position.max_scroll_extent()),
        (130.0, 125.0)
    );
    assert_eq!(marked.get(), 2);
}
