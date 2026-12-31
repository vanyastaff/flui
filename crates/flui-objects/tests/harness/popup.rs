//! Rows of [`RenderPopup`]: the page of a popup, laid out past its window's edge under ancestors
//! that clip and fade it (ADR-0536 §5, §6).

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{IdMint, LayerId, PopupId, RenderId};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_layer::{Layer, LayerNode, LayerTree, TrackTime};
use flui_objects::{
    RenderClipRect, RenderColoredBox, RenderConstrainedBox, RenderFlex, RenderInputRegion,
    RenderOpacity, RenderOverPopups, RenderPopup, RenderSemanticsAnnotations,
    RenderSliverToBoxAdapter, RenderStack, RenderTransform,
};
use flui_painting::DrawOp;
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_rendering::constraints::{AxisDirection, BoxConstraints};
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::StackParentData;
use flui_rendering::testing::{FrameRun, Probe, RenderTester, TreeNode, box_node, sliver_node};
use flui_semantics::SemanticsNode;

use super::sliver_testing::{MAIN, filler, frame, viewport};
use super::{annotated, labelled};

/// The window.
const WINDOW: Size = Size::new(200.0, 200.0);
/// Where the page lies in the window: from its corner past its edge.
const PAGE: Rect = Rect::from_ltrb(150.0, 120.0, 270.0, 240.0);

fn popup_id() -> PopupId {
    IdMint::new().next().expect("a fresh mint issues")
}

/// `child` placed at `corner` of the window.
fn at(corner: Point, child: TreeNode) -> TreeNode {
    child.with_stack_parent_data(
        StackParentData::new()
            .with_left(corner.x)
            .with_top(corner.y),
    )
}

/// The page: a labelled box that reports a region of the window's chrome.
fn page() -> TreeNode {
    annotated(RenderSemanticsAnnotations::from_configuration(labelled("page")).with_container(true))
        .label("page")
        .child(
            box_node(Mounted::new(RenderInputRegion::new(
                InputRegionKind::WindowMove,
            )))
            .child(box_node(RenderColoredBox::red(PAGE.width(), PAGE.height())).label("ink")),
        )
}

/// The window's content under [`page`], `shown` or not, whose popup stands under a clip to the window, at half
/// opacity, in a node of its own at half its size.
fn window(corner: Point, shown: bool) -> TreeNode {
    box_node(Mounted::new(RenderStack::new()))
        .child(
            box_node(RenderColoredBox::green(WINDOW.width, WINDOW.height))
                .label("content")
                .with_stack_parent_data(StackParentData::new().with_left(0.0).with_top(0.0)),
        )
        .child(
            box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge)))
                .with_stack_parent_data(
                    StackParentData::new()
                        .with_left(0.0)
                        .with_top(0.0)
                        .with_right(0.0)
                        .with_bottom(0.0),
                )
                .child(
                    annotated(
                        RenderSemanticsAnnotations::from_configuration(labelled("route"))
                            .with_container(true),
                    )
                    .label("route")
                    .child(
                        box_node(Mounted::new(RenderOpacity::new(0.5))).child(
                            box_node(Mounted::new(RenderStack::new())).child(at(
                                corner,
                                box_node(Mounted::new(RenderTransform::new(Matrix4::scaling(
                                    0.5, 0.5, 1.0,
                                ))))
                                .child(
                                    annotated(
                                        RenderSemanticsAnnotations::from_configuration(labelled(
                                            "holder",
                                        ))
                                        .with_container(true),
                                    )
                                    .label("holder")
                                    .child(
                                        box_node(Mounted::new(
                                            RenderPopup::new(popup_id()).shown(shown),
                                        ))
                                        .label("popup")
                                        .child(page()),
                                    ),
                                ),
                            )),
                        ),
                    ),
                ),
        )
}

fn run() -> FrameRun {
    run_at(PAGE.origin())
}

/// A frame of the window with the page at `corner`.
fn run_at(corner: Point) -> FrameRun {
    mounted(window(corner, true))
}

fn mounted(window: TreeNode) -> FrameRun {
    RenderTester::mount(window)
        .with_size(WINDOW)
        .with_semantics_enabled()
        .run_frame()
}

/// The popup layer of the frame's scene, and what is painted inside it in the layer's space.
fn popup_layer(tree: &LayerTree) -> (Rect, Vec<(Rect, Color)>) {
    let (id, layer) = tree
        .iter()
        .find_map(|(id, node)| match node.layer() {
            Layer::Popup(layer) => Some((id, **layer)),
            _ => None,
        })
        .expect("the popup has a layer");
    (layer.page(), ink_under(tree, id))
}

/// What is painted inside the layer `id` of `tree`, in the layer's space.
fn ink_under(tree: &LayerTree, id: LayerId) -> Vec<(Rect, Color)> {
    let mut ink = Vec::new();
    let mut open = vec![(id, Offset::ZERO)];
    while let Some((id, origin)) = open.pop() {
        let node: &LayerNode = tree.get(id).expect("a layer of the frame");
        let origin = origin + node.layer().local_translation();
        if let Layer::Picture(picture) = node.layer() {
            for command in picture.picture() {
                if let DrawOp::Rect { rect, paint } = &command.op {
                    let (x, y) = command.transform.transform_point(rect.left(), rect.top());
                    let rect = Rect::from_origin_size(
                        Point::new(x + origin.dx, y + origin.dy),
                        rect.size(),
                    );
                    ink.push((rect, paint.color));
                }
            }
        }
        open.extend(node.children().iter().map(|&child| (child, origin)));
    }
    ink
}

/// The page is drawn under its popup's layer from the layer's origin, wherever it lies: across the
/// edge of a clip to the window or far past it, where other content is not painted (ADR-0490 §6).
/// A change of the page is drawn there too.
#[test]
fn a_popup_boundary_paints_at_the_origin() {
    let whole = Rect::from_origin_size(Point::ZERO, PAGE.size());
    for corner in [PAGE.origin(), Point::new(10.0, 2000.0)] {
        let mut run = run_at(corner);
        let layer = |run: &FrameRun| popup_layer(run.layer_tree().expect("a painted frame"));
        assert_eq!(
            layer(&run),
            (whole, vec![(whole, Color::RED)]),
            "{corner:?}"
        );

        let ink = run.id("ink");
        flui_rendering::testing::update_render_object::<RenderColoredBox>(
            run.owner_mut(),
            ink,
            |ink| ink.set_color([0.0, 0.0, 1.0, 1.0]),
        );
        run.pump();
        assert_eq!(
            layer(&run),
            (whole, vec![(whole, Color::BLUE)]),
            "{corner:?}"
        );
    }
}

/// A position on the window meets what lies under the page; one on the popup's surface is tested
/// from the boundary in the page's own coordinates, past the window's edge too.
#[test]
fn a_popup_is_hit_on_its_own_surface_alone() {
    let run = run();
    let on_window = |x, y| run.hit_first(x, y);
    assert_eq!(on_window(160.0, 130.0), Some(run.id("content")));

    let on_popup = |x, y| -> Vec<RenderId> {
        let mut result = HitTestResult::new();
        run.owner().hit_test_from(
            run.id("popup"),
            Offset::new(x, y),
            PointerKind::Mouse,
            &mut result,
        );
        result.path().iter().map(|entry| entry.target).collect()
    };
    // (110, 110) of the page is (260, 230) of the window.
    assert_eq!(on_popup(110.0, 110.0).first(), Some(&run.id("ink")));
    assert!(on_popup(130.0, 10.0).is_empty(), "past the page");
}

/// The semantics node of the node labelled `name`.
fn published<'a>(run: &'a FrameRun, name: &str) -> (Rect, &'a SemanticsNode) {
    let owner = run.owner().semantics_owner().expect("semantics is enabled");
    let tree = owner.tree();
    tree.find_by_accessibility_id(run.id(name).into())
        .and_then(|id| Some((tree.window_rect(id)?, tree.get(id)?)))
        .unwrap_or_else(|| panic!("{name} has a semantics node"))
}

/// The page stays in the window's tree as a node of its own, its bounds uncut and unscaled by what
/// is above it, and no node above it clips its children, which would leave it out for a screen
/// reader.
#[test]
fn a_popup_page_is_published_whole_past_the_window() {
    let run = run();
    for name in ["popup", "page"] {
        let (rect, node) = published(&run, name);
        assert_eq!((rect, node.config().is_hidden()), (PAGE, false), "{name}");
        let revealed = run.owner().revealed_size(run.id(name), rect);
        assert_eq!(
            revealed,
            Some(PAGE.size()),
            "{name}: no edge of the window cuts it"
        );
    }
    for (name, is_page) in [("page", false), ("popup", true), ("holder", false)] {
        assert_eq!(published(&run, name).1.is_popup_page(), is_page, "{name}");
    }
    for name in ["route", "holder"] {
        assert!(!published(&run, name).1.clips_children(), "{name}");
    }
}

/// A row scrolled just past the edge is hidden, and a screen reader leaves out a hidden node with
/// all below it: a row that holds a popup is not, since its page is shown.
#[test]
fn a_node_past_the_edge_that_holds_a_popup_is_not_hidden() {
    let axis = AxisDirection::TopToBottom;
    let row = |name: &'static str, child| {
        sliver_node(RenderSliverToBoxAdapter::new()).child(
            annotated(
                RenderSemanticsAnnotations::from_configuration(labelled(name)).with_container(true),
            )
            .label(name)
            .child(child),
        )
    };
    let popup = box_node(Mounted::new(RenderPopup::new(popup_id()))).child(page());
    let plain = box_node(RenderColoredBox::red(PAGE.width(), 10.0));
    let run = frame(
        axis,
        viewport(
            axis,
            0.0,
            [
                filler(axis, MAIN + 10.0),
                row("plain", plain),
                row("holder", popup),
            ],
        ),
    );
    let hidden = |name| published(&run, name).1.config().is_hidden();
    assert_eq!(
        (hidden("plain"), hidden("holder"), hidden("page")),
        (true, false, false)
    );
}

/// A popup that opens and closes under a node that otherwise stays as it was changes whether the
/// row above it is hidden: a frame that walks only what changed says so as a whole walk does.
#[test]
fn a_row_past_the_edge_is_hidden_again_when_its_popup_goes() {
    let axis = AxisDirection::TopToBottom;
    let container = |name: &'static str| {
        annotated(
            RenderSemanticsAnnotations::from_configuration(labelled(name)).with_container(true),
        )
        .label(name)
    };
    // Past the box and past the page on every side, so the popup changes neither how far the box's
    // subtree reaches nor that the box clips no child of it.
    let wide = container("wide").child(box_node(RenderColoredBox::red(400.0, 200.0)));
    let popup = box_node(Mounted::new(RenderPopup::new(popup_id())))
        .label("popup")
        .child(page());
    // Of a fixed size, so a change of the stack's children lays out nothing above it.
    let inner = container("inner").child(
        box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(40.0, 10.0)),
        )))
        .child(
            box_node(Mounted::new(
                RenderStack::new().with_clip_behavior(Clip::None),
            ))
            .label("stack")
            .child(at(Point::ZERO, wide))
            .child(at(Point::ZERO, popup)),
        ),
    );
    // A second child: what a frame knows of a subtree it keeps where the tree branches.
    let beside = container("beside").child(box_node(RenderColoredBox::red(5.0, 5.0)));
    let row = container("row").child(
        box_node(Mounted::new(RenderFlex::row()))
            .child(beside)
            .child(inner),
    );
    let row = sliver_node(RenderSliverToBoxAdapter::new()).child(row);
    let mut run = frame(axis, viewport(axis, 0.0, [filler(axis, MAIN + 10.0), row]));
    let hidden = |run: &FrameRun| published(run, "row").1.config().is_hidden();
    assert!(!hidden(&run), "over an open popup");

    let (stack, popup) = (run.id("stack"), run.id("popup"));
    let all = run.owner().render_tree().children(stack).to_vec();
    let kept: Vec<RenderId> = all.iter().copied().filter(|&id| id != popup).collect();
    run.owner_mut().set_render_children(stack, &kept);
    run.pump();
    assert!(hidden(&run), "with the popup gone");

    run.owner_mut().set_render_children(stack, &all);
    run.pump();
    assert!(!hidden(&run), "over the popup opened again");
}

/// What the window says of the page's place: it is shown whole and at full opacity past the
/// clip, the fade and the scale above it, and no region of it is the window's chrome.
#[test]
fn a_popup_page_is_presented_whole_and_is_no_chrome_of_its_window() {
    let run = run();
    let nodes = run.owner().presented_nodes(TrackTime::ZERO);
    let ink = run.id("ink");
    let ink = nodes.iter().find(|node| node.id == ink).expect("drawn");
    assert_eq!((ink.visible, ink.opacity), (Some(PAGE), 1.0));

    let placed = run.owner().presented_placement(run.id("ink"));
    let placed = placed.expect("the page is drawn");
    assert_eq!(placed.clip, PAGE);
    assert_eq!(
        placed.transform,
        Matrix4::translation(PAGE.left(), PAGE.top(), 0.0)
    );

    assert_eq!(run.owner().input_regions(), Vec::<InputRegion>::new());
}

/// The pages the tree under its root holds, in the order they came: one taken out of its parent's
/// children stands in no window until it is put back.
#[test]
fn a_page_out_of_the_tree_is_no_popup_root() {
    let ids = IdMint::<PopupId>::new();
    let popup = |label| {
        let id = ids.next().expect("an id");
        let page = box_node(Mounted::new(RenderPopup::new(id))).label(label);
        (id, page.child(box_node(RenderColoredBox::red(5.0, 5.0))))
    };
    let ((menu, first), (submenu, second)) = (popup("menu"), popup("submenu"));
    let tree = box_node(Mounted::new(RenderStack::new())).label("stack");
    let tree = tree.child(first).child(second);
    let mut run = RenderTester::mount(tree)
        .with_constraints(BoxConstraints::tight(WINDOW))
        .run_frame();
    let shown = |run: &FrameRun| -> Vec<_> {
        let roots = run.owner().popup_roots();
        roots.map(|root| (root.popup, root.node)).collect()
    };
    let (stack, first, second) = (run.id("stack"), run.id("menu"), run.id("submenu"));
    assert_eq!(shown(&run), [(menu, first), (submenu, second)]);

    run.owner_mut().set_render_children(stack, &[second]);
    assert_eq!(shown(&run), [(submenu, second)]);
    run.owner_mut().set_render_children(stack, &[first, second]);
    assert_eq!(shown(&run), [(menu, first), (submenu, second)]);
}

/// A surface starts where the page it shows does, in the page's scale: the window's at the root,
/// and a popup's at its page. A node out of the tree is on neither.
///
/// Red-check: answer the identity for a node whatever it stands under, and the detached content
/// and the window without a root are placed.
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/popups.rs
/// -                None => return (self.root_id() == Some(at)).then_some(Matrix4::IDENTITY),
/// +                None => return Some(Matrix4::IDENTITY),
/// ```
#[test]
fn a_surface_is_placed_by_the_page_it_shows() {
    let mut run = run();
    let ids = ["content", "popup", "ink"].map(|label| run.id(label));
    let placed = |run: &FrameRun| {
        ids.map(|node| {
            let to_root = run.owner().surface_to_root(node)?;
            Some(to_root.transform_point(10.0, 20.0))
        })
    };
    let on_page = Some((PAGE.left() + 5.0, PAGE.top() + 10.0));
    assert_eq!(placed(&run), [Some((10.0, 20.0)), on_page, on_page]);

    let root = run.owner().root_id();
    run.owner_mut().set_root_id(None);
    assert_eq!(placed(&run), [None; 3], "without a root");
    run.owner_mut().set_root_id(root);

    run.owner_mut()
        .set_render_children(root.expect("the window has a root"), &[]);
    assert_eq!(placed(&run), [None; 3], "out of the tree");
}

/// A page with no place yet is laid out, and is on no surface, under no pointer and before no
/// screen reader.
#[test]
fn a_popup_that_is_not_shown_is_laid_out_alone() {
    let run = mounted(window(PAGE.origin(), false));
    assert_eq!(run.box_geometry(run.id("page")), PAGE.size());
    let tree = run.layer_tree().expect("a painted frame");
    let popups = tree
        .iter()
        .filter(|(_, node)| matches!(node.layer(), Layer::Popup(_)));
    assert_eq!(popups.count(), 0);
    let mut result = HitTestResult::new();
    let at = Offset::new(110.0, 110.0);
    run.owner()
        .hit_test_from(run.id("popup"), at, PointerKind::Mouse, &mut result);
    assert!(result.path().is_empty(), "{:?}", result.path());
    let semantics = run.owner().semantics_owner().expect("semantics is enabled");
    let page = semantics
        .tree()
        .find_by_accessibility_id(run.id("page").into());
    assert_eq!(page, None);
}

/// What `at`, a point of the window's content, meets first, and the point of it.
fn met(run: &FrameRun, at: Point) -> Option<(RenderId, (f64, f64))> {
    let mut result = HitTestResult::new();
    let offset = Offset::new(at.x, at.y);
    let hit = run
        .owner()
        .hit_test_with_popups(offset, PointerKind::Mouse, &mut result);
    assert_eq!(hit, !result.is_empty());
    let first = result.path().first()?;
    let to_target = first.transform.expect("an entry has its transform");
    Some((first.target, to_target.transform_point(at.x, at.y)))
}

/// A point of the window meets the page shown over it, past the window's edge too, at the window's
/// scale whatever scale the page is laid out under, and the window's content beside the page.
///
/// Red-check: walk the window's tree alone, or place the page by the whole of its transform.
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/popups.rs
/// -        let Some((page, corner)) = self.page_at(position) else {
/// +        let Some((page, corner)) = self.page_at(position).filter(|_| false) else {
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/popups.rs
/// -            self.hit_test_from(page, position - corner, query, result)
/// +            let whole = self.root_id.and_then(|root| self.transform_to(page, root));
/// +            let (x, y) = whole
/// +                .and_then(|whole| whole.try_inverse())
/// +                .expect("an inverse")
/// +                .transform_point(position.dx, position.dy);
/// +            self.hit_test_from(page, Offset::new(x, y), query, result)
/// ```
#[test]
fn a_point_of_the_window_meets_the_page_over_it() {
    let run = run();
    let (ink, content) = (run.id("ink"), run.id("content"));
    let on_page = |x, y| Point::new(PAGE.left() + x, PAGE.top() + y);
    for (x, y) in [(10.0, 20.0), (110.0, 20.0), (110.0, 110.0)] {
        assert_eq!(met(&run, on_page(x, y)), Some((ink, (x, y))));
    }
    let corner = Some(Offset::new(PAGE.left(), PAGE.top()));
    assert_eq!(run.owner().surface_corner(ink), corner);
    assert_eq!(run.owner().surface_corner(content), Some(Offset::ZERO));

    assert_eq!(
        met(&run, Point::new(10.0, 20.0)),
        Some((content, (10.0, 20.0)))
    );
    let past = PAGE.bottom_right();
    assert!(!run.owner().shows_popup_at(Offset::new(past.x, past.y)));
    assert_eq!(met(&run, past), None);

    let waiting = mounted(window(PAGE.origin(), false));
    let content = waiting.id("content");
    let at = on_page(10.0, 20.0);
    assert_eq!(
        met(&waiting, at),
        Some((content, (at.x, at.y))),
        "not placed yet"
    );
}

/// Of two pages the newer is over the older, and one hides what is under it where it holds nothing
/// to hit too.
///
/// Red-check: try the pages in the order they were inserted, or go on where one is not hit.
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/popups.rs
/// -        self.popups.iter().rev().find_map(|&page| {
/// +        self.popups.iter().find_map(|&page| {
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/popups.rs
/// -        let on_page = result.with_paint_offset(corner, |result| {
/// +        let query: HitQuery = query.into();
/// +        let on_page = result.with_paint_offset(corner, |result| {
/// @@
/// -        on_page.unwrap_or(false)
/// +        on_page.unwrap_or(false) || self.hit_test(position, query, result)
/// ```
#[test]
fn a_page_hides_what_is_under_it() {
    let ids = IdMint::<PopupId>::new();
    let page = |corner, label, child| {
        let popup = RenderPopup::new(ids.next().expect("an id"));
        at(corner, box_node(Mounted::new(popup)).child(child)).label(label)
    };
    let older = box_node(RenderColoredBox::red(60.0, 60.0)).label("older");
    let newer = box_node(Mounted::new(RenderStack::new()))
        .child(box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight(Size::new(60.0, 60.0)),
        ))))
        .child(at(
            Point::ZERO,
            box_node(RenderColoredBox::red(20.0, 20.0)).label("newer"),
        ));
    let run = mounted(
        box_node(Mounted::new(RenderStack::new()))
            .child(box_node(RenderColoredBox::green(
                WINDOW.width,
                WINDOW.height,
            )))
            .child(page(Point::ZERO, "menu", older))
            .child(page(Point::new(30.0, 30.0), "submenu", newer)),
    );
    let first = |x, y| met(&run, Point::new(x, y)).map(|(target, _)| target);
    assert_eq!(first(10.0, 10.0), Some(run.id("older")));
    assert_eq!(first(40.0, 40.0), Some(run.id("newer")));
    for (x, y) in [(55.0, 55.0), (80.0, 80.0)] {
        assert_eq!(first(x, y), None, "an empty part of the newer page");
        assert!(run.owner().shows_popup_at(Offset::new(x, y)));
    }
}

/// What goes over the popups is drawn wherever it lies, past the edge of a clip to the window too,
/// where the page of a popup may be and other content is not painted, and a change of it is drawn
/// there. Its layer stands where it is painted, inside the clip that cuts it in the window.
///
/// Red-check: paint the children with no layer, or give the scope's ink the reach it has in the
/// window.
/// ```diff
/// /crates/flui-rendering/src/context/paint.rs
/// -        self.rec.push_scope(FragmentScope::OverPopups);
///          f(self);
/// -        self.rec.pop_scope();
/// ```
/// ```diff
/// /crates/flui-rendering/src/pipeline/owner/paint/reach.rs
/// -            | FragmentScope::OverPopups => Self::Pinned,
/// +            => Self::Pinned,
/// +            FragmentScope::OverPopups => Self::Through,
/// ```
pub(crate) fn harness_over_popups_are_painted_past_the_window() {
    let run_at = |x| {
        let ink = box_node(RenderColoredBox::red(30.0, 20.0)).label("ink");
        let over = box_node(Mounted::new(RenderOverPopups)).child(ink);
        mounted(
            box_node(Mounted::new(RenderClipRect::new(Clip::HardEdge))).child(
                box_node(Mounted::new(RenderStack::new()))
                    // A clip leaves out one of several children, and never an only one.
                    .child(box_node(RenderColoredBox::green(5.0, 5.0)))
                    .child(at(Point::new(x, 40.0), over)),
            ),
        )
    };
    let shown = |run: &FrameRun| {
        let tree = run.layer_tree().expect("a painted frame");
        let over = tree
            .iter()
            .find_map(|(id, node)| matches!(node.layer(), Layer::OverPopups(_)).then_some(id));
        let over = over.expect("it has a layer");
        ink_under(tree, over)
    };
    for x in [50.0, 1000.0] {
        let mut run = run_at(x);
        let rect = Rect::from_xywh(x, 40.0, 30.0, 20.0);
        assert_eq!(shown(&run), vec![(rect, Color::RED)], "{x}");
        let ink = run.id("ink");
        flui_rendering::testing::update_render_object::<RenderColoredBox>(
            run.owner_mut(),
            ink,
            |ink| ink.set_color([0.0, 0.0, 1.0, 1.0]),
        );
        run.pump();
        assert_eq!(shown(&run), vec![(rect, Color::BLUE)], "{x}");
    }
}
