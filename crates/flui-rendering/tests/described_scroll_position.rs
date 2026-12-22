//! A node that describes a scroll position is published with the position of the frame, whoever
//! changed it: layout tells no listener, and nothing else in the frame touches the node.

use flui_foundation::Leaf;
use flui_foundation::geometry::Size;
use flui_foundation::{Subscription, inspect::Inspect};
use flui_rendering::{
    RenderUpdateImpact,
    context::BoxLayoutContext,
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    testing::{FrameRun, Probe, RenderTester, box_node, update_render_object},
    traits::RenderBox,
    view::{OffsetWriteCause, ScrollPosition, ViewportLayout, ViewportOffset},
};
use flui_semantics::SemanticsConfiguration;

use crate::semantics_assembly::{SemanticsContainer, constraints};

/// Describes a position as a scroll view's node does, and lays its child out at one size.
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
                    .child(box_node(viewport).label("viewport")),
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
        .listen(std::rc::Rc::new(|| panic!("listener failure")));

    let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        writer.set_pixels(40.0, OffsetWriteCause::UserInput);
    }));
    assert!(failure.is_err(), "the listener's panic is the caller's");
    run.pump();
    assert_eq!(published(&run), (Some(40.0), Some(100.0)));
}
