//! What a point hits in Flutter, beside [`flutter_corpus`](super::flutter_corpus)'s layouts: each
//! case of `tests/fixtures/flutter-3.50.4/hits.json` is a tree of boxes, and `hit_paths.json` holds
//! what Flutter 3.50.4 hits at each point of a grid over it. `viewport_hits.json` holds the same for
//! the cases of [`flutter_viewport_corpus`](super::flutter_viewport_corpus).
//!
//! An answer lists the boxes on the path, the innermost first, each by its place in the case and the
//! point as that box sees it. An `AbsorbPointer` that absorbs, a `Transform` and a
//! `FractionalTranslation` stand on the path in FLUI and not in Flutter; they have nothing to be told,
//! so both sides leave them out. A case that FLUI keeps apart from Flutter on purpose says why in
//! `departs` (ADR-0027).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Size};
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{
    OvalClip, OverflowBoxFit, RRectClip, RectClip, RenderAbsorbPointer, RenderClipOval,
    RenderClipRRect, RenderClipRect, RenderConstrainedOverflowBox, RenderDecoratedBox,
    RenderFittedBox, RenderFractionalTranslation, RenderIgnorePointer, RenderListener,
    RenderMouseRegion, RenderOffstage, RenderOpacity, RenderPhysicalModel, RenderRotatedBox,
    RenderSizedOverflowBox, RenderTransform, SurfaceOutline, TranslationFraction,
};
use flui_painting::paint::Clip;
use flui_painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_painting::{BoxFit, BoxShape};
use flui_rendering::layout::Mounted;
use flui_rendering::pipeline::PipelineOwner;
use flui_rendering::testing::{RenderTester, TreeNode, box_node, inspect};
use serde_json::Value;

use super::flutter_corpus::{
    alignment, assert_names_each_case_once, cases, constraints, maybe, number, preorder,
    read_answers, text, tree,
};

fn flag(node: &Value, field: &str) -> bool {
    node[field]
        .as_bool()
        .unwrap_or_else(|| panic!("{field} is true or false in {node}"))
}

fn clip(node: &Value) -> Clip {
    if flag(node, "cuts") {
        Clip::HardEdge
    } else {
        Clip::None
    }
}

fn behavior(node: &Value) -> HitTestBehavior {
    match text(node, "behavior") {
        "deferToChild" => HitTestBehavior::DeferToChild,
        "opaque" => HitTestBehavior::Opaque,
        "translucent" => HitTestBehavior::Translucent,
        other => panic!("no hit test behavior {other}"),
    }
}

fn fit(name: &str) -> BoxFit {
    match name {
        "fill" => BoxFit::Fill,
        "contain" => BoxFit::Contain,
        "cover" => BoxFit::Cover,
        "fitWidth" => BoxFit::FitWidth,
        "fitHeight" => BoxFit::FitHeight,
        "none" => BoxFit::None,
        "scaleDown" => BoxFit::ScaleDown,
        other => panic!("no fit {other}"),
    }
}

/// The radius of a node's corners, or `None` where it is a circle.
fn radius(node: &Value) -> Option<BorderRadius> {
    (!node["circle"].as_bool().unwrap_or(false))
        .then(|| BorderRadius::circular(number(node, "radius")))
}

/// The render box of `node`, without its child: a box with one child that changes what a point
/// hits, and not only where its child lies.
pub(super) fn one_child_box(node: &Value) -> TreeNode {
    let color = Color::rgb(0x33, 0x66, 0x99);
    match text(node, "kind") {
        "Listener" => box_node(Mounted::new(RenderListener::new(behavior(node)))),
        "MouseRegion" => box_node(Mounted::new(
            RenderMouseRegion::new()
                .with_opaque(flag(node, "opaque"))
                .with_behavior(behavior(node)),
        )),
        "IgnorePointer" => box_node(Mounted::new(RenderIgnorePointer::new(flag(node, "on")))),
        "AbsorbPointer" => box_node(Mounted::new(RenderAbsorbPointer::new(flag(node, "on")))),
        "Offstage" => box_node(Mounted::new(RenderOffstage::new(flag(node, "on")))),
        "Opacity" => box_node(Mounted::new(RenderOpacity::new(number(node, "opacity")))),
        "DecoratedBox" => {
            let filled = BoxDecoration::with_color(color);
            box_node(Mounted::new(RenderDecoratedBox::new(match radius(node) {
                Some(radius) => filled.set_border_radius(Some(radius)),
                None => filled.set_shape(BoxShape::Circle),
            })))
        }
        "PhysicalModel" => box_node(Mounted::new(
            RenderPhysicalModel::new(color)
                .with_outline(match radius(node) {
                    Some(radius) => SurfaceOutline::Rounded(radius),
                    None => SurfaceOutline::Oval,
                })
                .with_clip_behavior(clip(node)),
        )),
        "ClipRect" => box_node(Mounted::new(RenderClipRect::of(
            RectClip::default(),
            clip(node),
        ))),
        "ClipOval" => box_node(Mounted::new(RenderClipOval::of(
            OvalClip::default(),
            clip(node),
        ))),
        "ClipRRect" => box_node(Mounted::new(RenderClipRRect::of(
            RRectClip(BorderRadius::circular(number(node, "radius"))),
            clip(node),
        ))),
        "Transform" => {
            let matrix = Matrix4::translation(number(node, "dx"), number(node, "dy"), 0.0)
                * Matrix4::rotation_z(number(node, "degrees").to_radians())
                * Matrix4::scaling(number(node, "scaleX"), number(node, "scaleY"), 1.0);
            box_node(Mounted::new(
                RenderTransform::new(matrix)
                    .with_alignment(
                        maybe(node, "alignmentX")
                            .map(|_| alignment(node, "alignmentX", "alignmentY")),
                    )
                    .with_origin(
                        maybe(node, "originX").map(|x| Offset::new(x, number(node, "originY"))),
                    )
                    .with_transform_hit_tests(flag(node, "hits")),
            ))
        }
        "FractionalTranslation" => box_node(Mounted::new(RenderFractionalTranslation::new(
            TranslationFraction::new(number(node, "dx"), number(node, "dy")),
            flag(node, "hits"),
        ))),
        "RotatedBox" => box_node(Mounted::new(RenderRotatedBox::new(
            node["quarterTurns"]
                .as_i64()
                .and_then(|turns| i32::try_from(turns).ok())
                .expect("a case turns a box by whole quarters"),
        ))),
        "FittedBox" => box_node(Mounted::new(RenderFittedBox::new(
            fit(text(node, "fit")),
            alignment(node, "x", "y"),
            clip(node),
        ))),
        "OverflowBox" => box_node(Mounted::new(RenderConstrainedOverflowBox::new(
            alignment(node, "x", "y"),
            maybe(node, "minWidth"),
            maybe(node, "maxWidth"),
            maybe(node, "minHeight"),
            maybe(node, "maxHeight"),
            OverflowBoxFit::Max,
        ))),
        "SizedOverflowBox" => box_node(Mounted::new(RenderSizedOverflowBox::new(
            alignment(node, "x", "y"),
            Size::new(number(node, "width"), number(node, "height")),
        ))),
        other => panic!("no render box for a node of kind {other}"),
    }
}

/// The cases, as the generator reads them.
const CASES: &str = include_str!("../fixtures/flutter-3.50.4/hits.json");

/// Where the generator writes what a grid of points hits, below the crate's directory.
const ANSWERS: &str = "tests/fixtures/flutter-3.50.4/hit_paths.json";

/// The fewest cases the corpus holds, a floor on the count.
const FEWEST: usize = 38;

/// How far a point may be from Flutter's in a box, in logical pixels: a turned box is told apart by
/// the order of the operations on its matrix.
const TOLERANCE: f64 = 1e-6;

/// The boxes a point of the root hits, the innermost first, each with the point as it sees it.
///
pub(super) fn path_of(owner: &PipelineOwner, [x, y]: [f64; 2]) -> Vec<(RenderId, Point)> {
    inspect::hit_path_with_transforms(owner, x, y)
        .into_iter()
        .map(|(id, transform)| {
            let (x, y) = transform
                .expect("an entry of the path has its transform")
                .transform_point(x, y);
            (id, Point::new(x, y))
        })
        .collect()
}

/// What a case whose layout departs from Flutter's says of its hits.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OtherLayouts {
    /// Nothing: its boxes lie elsewhere.
    Skipped,
    /// They depart too, at one point at least.
    Part,
}

/// Holds what `hits` answers for each point of `answers`, a file below the crate's directory, to
/// Flutter's answer there, and gives the number of points compared.
///
/// Fails if the file answers other cases, or naming each case and point that differ.
pub(super) fn assert_hits_as_flutter_does<Ask: Fn([f64; 2]) -> Vec<Vec<f64>>>(
    asked: &Value,
    answers: &str,
    departing: OtherLayouts,
    hits: impl Fn(&Value) -> Ask,
) -> usize {
    let answers = read_answers(answers);
    let names = |corpus: &Value| {
        let names = cases(corpus)
            .iter()
            .map(|case| text(case, "name").to_owned());
        names.collect::<Vec<String>>()
    };
    assert_eq!(
        names(&answers),
        names(asked),
        "the answers are of the cases asked; run generator/ again"
    );
    let mut compared = 0;
    let mut differing = Vec::new();
    for (case, answer) in cases(asked).iter().zip(cases(&answers)) {
        let name = text(case, "name");
        let departs = case.get("departs").and_then(Value::as_str);
        if departs.is_some() && departing == OtherLayouts::Skipped {
            continue;
        }
        let ask = hits(case);
        let mut parts = Vec::new();
        for point in answer["points"].as_array().expect("an answer lists points") {
            let (x, y, theirs): (f64, f64, Option<Vec<Vec<f64>>>) =
                serde_json::from_value(point.clone()).expect("a point is `[x, y, hits]`");
            // Flutter hits a box here elsewhere than it paints it.
            let Some(theirs) = theirs else { continue };
            compared += 1;
            let ours = ask([x, y]);
            let agree = theirs.len() == ours.len()
                && theirs.iter().zip(&ours).all(|(theirs, ours)| {
                    theirs.len() == ours.len()
                        && theirs
                            .iter()
                            .zip(ours)
                            .all(|(theirs, ours)| (theirs - ours).abs() <= TOLERANCE)
                });
            if !agree {
                parts.push(format!("  ({x}, {y}): Flutter {theirs:?}, FLUI {ours:?}"));
            }
        }
        match (parts.is_empty(), departs) {
            (false, None) => differing.push(format!("{name}:\n{}", parts.join("\n"))),
            (true, Some(reason)) => differing.push(format!(
                "{name} agrees with Flutter now, so it no longer departs ({reason})"
            )),
            _ => {}
        }
    }
    assert!(
        differing.is_empty(),
        "{} case(s) are hit otherwise than in Flutter 3.50.4:\n{}",
        differing.len(),
        differing.join("\n")
    );
    compared
}

/// Whether a box of `node` has nothing to be told by a hit, and stands on FLUI's path alone.
fn is_bystander(node: &Value) -> bool {
    match text(node, "kind") {
        "AbsorbPointer" => flag(node, "on"),
        "Transform" | "FractionalTranslation" => true,
        _ => false,
    }
}

/// `case` laid out, asked for each point: the boxes on its path, each with its place and the point
/// as the box sees it.
fn hits(case: &Value) -> impl Fn([f64; 2]) -> Vec<Vec<f64>> + use<> {
    let run = RenderTester::mount(tree(&case["tree"]))
        .with_constraints(constraints(case))
        .run_layout();
    let mut places = Vec::new();
    let mut pending = vec![run.root()];
    while let Some(id) = pending.pop() {
        places.push(id);
        pending.extend(run.owner().render_tree().children(id).iter().rev());
    }
    let bystanders = preorder(&case["tree"]).into_iter().map(is_bystander);
    let bystanders = bystanders.collect::<Vec<bool>>();
    assert_eq!(
        places.len(),
        bystanders.len(),
        "a render object for each node"
    );
    move |point| {
        path_of(run.owner(), point)
            .into_iter()
            .filter_map(|(id, seen)| {
                let place = places.iter().position(|&placed| placed == id);
                let place = place.expect("a hit box is of the tree");
                (!bystanders[place]).then(|| vec![place as f64, seen.x, seen.y])
            })
            .collect()
    }
}

/// Every point of a grid over every case hits the boxes Flutter 3.50.4 hits there, in its order and
/// at the same point of each; a case that departs from Flutter on purpose names why, and still
/// departs.
///
/// Fails naming each case and point that differ, or a case listed as departing whose points agree.
#[test]
fn every_point_of_a_box_hits_what_it_hits_in_flutter() {
    let asked: Value = serde_json::from_str(CASES).expect("hits.json is JSON");
    assert_names_each_case_once(cases(&asked), FEWEST);
    let compared = assert_hits_as_flutter_does(&asked, ANSWERS, OtherLayouts::Part, hits);
    assert!(
        compared >= 1500,
        "{compared} points compared, at least 1500"
    );
}
