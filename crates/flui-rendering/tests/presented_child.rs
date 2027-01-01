//! A box that shows its child elsewhere than the layout placed it (`Hooks::present`), and one that
//! keeps where that was (`Kept`): ADR-0521 §3 and §6.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Leaf;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{RenderColoredBox, RenderSemanticsAnnotations};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::context::BoxLayoutContext;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LayoutContext, Mounted, One, Presented, Render, RenderConfig,
    Room,
};
use flui_rendering::parent_data::BoxParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node};
use flui_rendering::traits::RenderBox;
use flui_rendering::{RenderError, RenderResult};
use flui_semantics::SemanticsConfiguration;

/// 100 by 100, with its child in the room of its own size at (10, 20), shown as `seen` says.
#[derive(Debug, RenderConfig)]
struct Shows {
    #[affects(paint)]
    seen: Option<Presented>,
}

impl Inspect for Shows {
    fn kind(&self) -> &'static str {
        "Shows"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Shows {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.present(|shown| shown.node.seen);
}

impl BoxLayout for Shows {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            child.layout(room.loosen())?.place(Offset::new(10.0, 20.0));
        }
        Ok(Size::new(100.0, 100.0))
    }
}

/// A child of 20 by 10 at (10, 20) in a box of 100 by 100, seen as `seen` says.
fn shown(seen: Option<Presented>) -> FrameRun {
    let mut described = SemanticsConfiguration::new();
    described.set_label("child");
    RenderTester::mount(
        box_node(Mounted::new(Shows { seen })).child(
            box_node(Mounted::new(
                RenderSemanticsAnnotations::from_configuration(described).with_container(true),
            ))
            .label("child")
            .child(box_node(RenderColoredBox::red(20.0, 10.0))),
        ),
    )
    .with_constraints(BoxConstraints::tight(Size::new(100.0, 100.0)))
    .with_semantics_enabled()
    .run_frame()
}

fn is_hit(run: &FrameRun, x: f64, y: f64) -> bool {
    run.hit(x, y).contains(&run.id("child"))
}

fn is_described(run: &FrameRun) -> bool {
    let semantics = run.pipeline().semantics_owner().expect("enabled");
    semantics
        .tree()
        .iter()
        .any(|(_, node)| node.label().is_some_and(|label| label == "child"))
}

fn transforms(run: &FrameRun) -> usize {
    let layers = run.structure();
    layers
        .iter()
        .filter(|layer| layer.contains("Transform"))
        .count()
}

/// Where the corner of the child is, as the coordinates of the box say.
fn corner(run: &FrameRun) -> (f64, f64) {
    run.owner()
        .transform_to(run.id("child"), run.root())
        .expect("the child stands below the root")
        .transform_point(0.0, 0.0)
}

/// One matrix over where the layout placed the child moves the picture, the hits and the
/// coordinates together.
#[test]
fn a_matrix_moves_picture_hits_and_coordinates() {
    let doubled = Matrix4::scaling(2.0, 2.0, 1.0);
    let run = shown(Some(Presented::through(doubled)));
    // (10, 20) to (30, 30), doubled.
    assert_eq!(corner(&run), (20.0, 40.0));
    assert!(is_hit(&run, 58.0, 58.0));
    assert!(is_described(&run));
    assert!(!is_hit(&run, 12.0, 22.0), "where the layout placed it");
    assert_eq!(transforms(&run), 1);
    let hit = run
        .hit_with_transforms(30.0, 50.0)
        .into_iter()
        .find(|(id, _)| *id == run.id("child"))
        .and_then(|(_, transform)| transform)
        .expect("the child is hit through a matrix");
    let local = flui_rendering::testing::inspect::localize_hit_point(hit, 30.0, 50.0);
    assert_eq!(local, Some(Offset::new(5.0, 5.0)));
}

/// A plain move is drawn without a layer, and takes the hits along or leaves them.
#[test]
fn a_move_has_no_layer() {
    let moved = Presented::moved_by(Offset::new(40.0, 0.0));
    let run = shown(Some(moved));
    assert_eq!(corner(&run), (50.0, 20.0));
    assert_eq!(transforms(&run), 0);
    let red = run.draw_list().rects();
    assert_eq!(
        red.iter().map(|(rect, _)| *rect).collect::<Vec<_>>(),
        [Rect::from_ltwh(50.0, 20.0, 20.0, 10.0)]
    );
    assert!(is_hit(&run, 55.0, 25.0) && !is_hit(&run, 15.0, 25.0));

    let run = shown(Some(moved.hits_follow(false)));
    assert_eq!(
        corner(&run),
        (50.0, 20.0),
        "the coordinates are the picture's"
    );
    assert!(!is_hit(&run, 55.0, 25.0) && is_hit(&run, 15.0, 25.0));
}

/// A child shown nowhere, or through a matrix that leaves no area of it, is not drawn, not hit and
/// not described.
#[test]
fn a_child_shown_nowhere_reaches_nobody() {
    let flat = Presented::through(Matrix4::scaling(0.0, 1.0, 1.0));
    let not_a_number = Presented::through(Matrix4::scaling(f64::NAN, 1.0, 1.0));
    for (name, seen) in [
        ("nowhere", None),
        ("flat", Some(flat)),
        ("flat, hit where it lies", Some(flat.hits_follow(false))),
        ("not a number", Some(not_a_number)),
    ] {
        let run = shown(seen);
        assert!(run.draw_list().colors().is_empty(), "{name}");
        assert!(!is_described(&run), "{name}");
        assert!(
            !is_hit(&run, 15.0, 25.0) && !is_hit(&run, 0.0, 25.0),
            "{name}"
        );
    }
}

/// What the hooks of a box read of its child.
type Read = (Option<Rect>, bool, bool);

/// Where a hook writes what it read.
#[derive(Debug, Clone, Default, PartialEq)]
struct Notes(Rc<Cell<Option<Read>>>);

/// How a body ends once it has placed the child.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum End {
    #[default]
    Well,
    Fails,
    Panics,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Body(Rc<Cell<End>>);

/// 50 by 50, with its child at (`left`, 0): writes down what a paint reads of it.
#[derive(Debug, RenderConfig)]
struct Watches {
    #[affects(layout)]
    left: f64,
    #[affects(none)]
    read: Notes,
    #[affects(none)]
    body: Body,
}

impl Inspect for Watches {
    fn kind(&self) -> &'static str {
        "Watches"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Watches {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.hit_self(|shown, _| {
        let read = (shown.child_rect(), shown.is_sound(), shown.overflows());
        shown.node.read.0.set(Some(read));
        true
    });
}

impl BoxLayout for Watches {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            child
                .layout(room.loosen())?
                .place(Offset::new(self.left, 0.0));
        }
        match self.body.0.get() {
            End::Well => Ok(Size::new(50.0, 50.0)),
            End::Fails => Err(RenderError::contract_violation("Watches", "told to")),
            End::Panics => panic!("told to"),
        }
    }
}

/// 20 by 20, until it is told to fail.
#[derive(Debug)]
struct Fails(Rc<Cell<bool>>);

impl Inspect for Fails {
    fn kind(&self) -> &'static str {
        "Fails"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl RenderBox for Fails {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        _: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        if self.0.get() {
            return Err(RenderError::contract_violation("Fails", "told to"));
        }
        Ok(Size::new(20.0, 20.0))
    }
}

fn watches_with(left: f64, read: &Notes, body: &Body) -> TreeNode {
    box_node(Mounted::new(Watches {
        left,
        read: read.clone(),
        body: body.clone(),
    }))
}

fn watches(left: f64, read: &Notes) -> TreeNode {
    watches_with(left, read, &Body::default())
}

fn read_of(run: &FrameRun, read: &Notes) -> Read {
    let _ = run.hit(45.0, 45.0);
    read.0.get().expect("the box itself is hit")
}

/// The rect is where the body placed the child; a rounding error past a side does not leave the
/// box; without a child there is nothing to leave it.
#[test]
fn a_box_knows_where_its_child_lies() {
    for (left, overflows) in [
        (5.0, false),
        (30.0 + 1e-12, false),
        (31.0, true),
        (-1.0, true),
    ] {
        let read = Notes::default();
        let run = RenderTester::mount(
            watches(left, &read).child(box_node(RenderColoredBox::red(20.0, 20.0))),
        )
        .with_constraints(BoxConstraints::tight(Size::new(50.0, 50.0)))
        .run_frame();
        let rect = Rect::from_ltwh(left, 0.0, 20.0, 20.0);
        assert_eq!(
            read_of(&run, &read),
            (Some(rect), true, overflows),
            "{left}"
        );
    }
    let read = Notes::default();
    let run = RenderTester::mount(watches(31.0, &read))
        .with_constraints(BoxConstraints::tight(Size::new(50.0, 50.0)))
        .run_frame();
    assert_eq!(read_of(&run, &read), (None, true, false));
}

/// From a layout that fails until one that does not, the place is not known, and a box that cuts
/// what leaves it takes the child for leaving.
#[test]
fn a_failed_layout_makes_the_place_unknown() {
    let read = Notes::default();
    let fails = Rc::new(Cell::new(false));
    let mut run = RenderTester::mount(
        watches(5.0, &read).child(box_node(Fails(Rc::clone(&fails))).label("leaf")),
    )
    .with_constraints(BoxConstraints::tight(Size::new(50.0, 50.0)))
    .run_frame();
    let kept = Some(Rect::from_ltwh(5.0, 0.0, 20.0, 20.0));
    assert_eq!(read_of(&run, &read), (kept, true, false));

    for (failing, is_sound) in [(true, false), (false, true)] {
        fails.set(failing);
        let (root, leaf) = (run.root(), run.id("leaf"));
        run.owner_mut().mark_needs_layout(leaf);
        run.owner_mut().mark_needs_layout(root);
        let _ = run.try_pump();
        let (_, sound, overflows) = read_of(&run, &read);
        assert_eq!(
            (sound, overflows),
            (is_sound, !is_sound),
            "failing: {failing}"
        );
    }
}

/// The same where the body of the box itself ends badly, after it placed the child.
#[test]
fn a_body_that_ends_badly_makes_the_place_unknown() {
    let read = Notes::default();
    let body = Body::default();
    let mut run = RenderTester::mount(
        watches_with(5.0, &read, &body).child(box_node(RenderColoredBox::red(20.0, 20.0))),
    )
    .with_constraints(BoxConstraints::tight(Size::new(50.0, 50.0)))
    .run_frame();
    for (end, is_sound) in [
        (End::Fails, false),
        (End::Well, true),
        (End::Panics, false),
        (End::Well, true),
    ] {
        body.0.set(end);
        let root = run.root();
        run.owner_mut().mark_needs_layout(root);
        let _ = run.try_pump();
        assert_eq!(read_of(&run, &read).1, is_sound, "{end:?}");
    }
}
