//! The regions a host authors among its children, read in the places it names
//! ([`SemanticsRegions::among_children`](flui_semantics::SemanticsRegions)).

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::{BoxLayoutContext, PaintContext};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, box_node};
use flui_rendering::traits::RenderBox;
use flui_semantics::{
    InterleavedRegion, SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey,
    SemanticsRegions,
};

use crate::semantics_assembly::SemanticsLeaf;

/// A host of children 20 by 20 in a row, with a region of its own before and after all of them and
/// `among` between them: the slot each is read before, and its label.
#[derive(Debug, Default)]
pub(crate) struct Host {
    pub(crate) among: Vec<(usize, &'static str)>,
    /// The slot of a child it presents to no walk.
    pub(crate) unvisited: Option<usize>,
    /// The label of a region among the children that blocks what is presented before it.
    pub(crate) bar: Option<&'static str>,
    pub(crate) excludes_subtree: bool,
    pub(crate) paint_panics: Rc<Cell<bool>>,
}

/// A region labelled `label`, keyed by it.
fn region(key: usize, label: &str) -> SemanticsRegion {
    let mut config = SemanticsConfiguration::new();
    config.set_label(label);
    SemanticsRegion::new(
        SemanticsRegionKey(u64::try_from(key).expect("a test has few regions")),
        Rect::from_ltwh(0.0, 0.0, 10.0, 10.0),
        config,
    )
}

impl Inspect for Host {
    fn kind(&self) -> &'static str {
        "Host"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Host {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let mut left = 0.0;
        for slot in 0..ctx.child_count() {
            let size = ctx.layout_child(slot, BoxConstraints::loose(Size::new(20.0, 20.0)))?;
            ctx.position_child(slot, Offset::new(left, 0.0));
            left += size.width;
        }
        Ok(ctx.constraints().constrain(Size::new(left, 20.0)))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        assert!(!self.paint_panics.get(), "Host: armed");
        ctx.paint_children();
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_explicit_child_nodes(true);
    }

    fn excludes_semantics_subtree(&self) -> bool {
        self.excludes_subtree
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.unvisited != Some(child_slot)
    }

    fn semantics_regions(&self, _size: Size) -> SemanticsRegions {
        SemanticsRegions {
            before_children: vec![region(0, "before")],
            among_children: self
                .among
                .iter()
                .enumerate()
                .map(|(key, &(before_child, label))| InterleavedRegion {
                    before_child,
                    region: {
                        let mut region = region(key, label);
                        region
                            .config
                            .set_blocks_previous_siblings(self.bar == Some(label));
                        region
                    },
                })
                .collect(),
            after_children: vec![region(0, "after")],
            ..SemanticsRegions::default()
        }
    }
}

/// `host` over three children labelled `c0`, `c1` and `c2`.
pub(crate) fn mount(host: Host) -> FrameRun {
    mount_ranked(host, [0; 3])
}

/// [`mount`], with the reading rank of each child.
pub(crate) fn mount_ranked(host: Host, [c0, c1, c2]: [i32; 3]) -> FrameRun {
    let child = |label, reading_rank| {
        box_node(SemanticsLeaf {
            reading_rank,
            ..SemanticsLeaf::new(20.0).with_label(label)
        })
        .label(label)
    };
    RenderTester::mount(
        box_node(host)
            .label("host")
            .child(child("c0", c0))
            .child(child("c1", c1))
            .child(child("c2", c2)),
    )
    .with_size(Size::new(100.0, 40.0))
    .with_semantics_enabled()
    .try_run_frame()
    .expect("a paint panic is contained in its node")
}

/// The labels under the root of `run`'s semantics, in the order they are read.
pub(crate) fn read(run: &FrameRun) -> Vec<String> {
    let owner = run.owner().semantics_owner().expect("semantics enabled");
    let root = owner.root().expect("the host forms the root");
    owner
        .get(root)
        .expect("the root is live")
        .children()
        .iter()
        .map(|&child| {
            let node = owner.get(child).expect("a child of a live node is live");
            node.label()
                .expect("every node here is labelled")
                .to_owned()
        })
        .collect()
}

/// A region is read before the child of the slot it names, also where that child is not visited;
/// one whose slot is below its predecessor's is read right after it, and one past the last child
/// after all of them. A host whose children are not presented, since it leaves its subtree out or
/// its paint panicked, still reads all three lists.
#[test]
fn regions_among_children_are_read_between_them() {
    let among = || vec![(0, "r0"), (1, "r1"), (3, "r3")];
    let cases: [(&str, Host, &[&str]); 5] = [
        (
            "one before each place",
            Host {
                among: among(),
                ..Host::default()
            },
            &["before", "r0", "c0", "r1", "c1", "c2", "r3", "after"],
        ),
        (
            "a child that is not visited",
            Host {
                among: among(),
                unvisited: Some(1),
                ..Host::default()
            },
            &["before", "r0", "c0", "r1", "c2", "r3", "after"],
        ),
        (
            "entries out of slot order",
            Host {
                among: vec![(2, "r2"), (0, "r0"), (2, "r2 again")],
                ..Host::default()
            },
            &["before", "c0", "c1", "r2", "r0", "r2 again", "c2", "after"],
        ),
        (
            "a slot past the last child",
            Host {
                among: vec![(1, "r1"), (9, "r9")],
                ..Host::default()
            },
            &["before", "c0", "r1", "c1", "c2", "r9", "after"],
        ),
        (
            "a subtree left out",
            Host {
                among: among(),
                excludes_subtree: true,
                ..Host::default()
            },
            &["before", "r0", "r1", "r3", "after"],
        ),
    ];
    for (case, host, expected) in cases {
        assert_eq!(read(&mount(host)), expected, "{case}");
    }

    let paint_panics = Rc::new(Cell::new(false));
    let mut run = mount(Host {
        among: among(),
        paint_panics: Rc::clone(&paint_panics),
        ..Host::default()
    });
    assert_eq!(read(&run).len(), 8, "premise: painted with its children");
    paint_panics.set(true);
    let host = run.id("host");
    run.owner_mut().mark_needs_paint(host);
    run.try_pump()
        .expect("a paint panic is contained in its node");
    assert_eq!(
        read(&run),
        ["before", "r0", "r1", "r3", "after"],
        "a host whose paint is poisoned"
    );
}
