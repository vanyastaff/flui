//! Flutter's layout numbers, ADR-0406's independent source for layout geometry: each case of
//! `tests/fixtures/flutter-3.50.4/cases.json` is a tree of boxes under constraints, and the Dart
//! test in `generator/` writes `layout.json` beside it, run by that Flutter: Flutter
//! 3.50.4's answer, the offset from the case's root and the size of every node.
//!
//! A node is one render box: `SizedBox`, `ConstrainedBox`, `Padding`, `Align`, `AspectRatio`,
//! `IntrinsicWidth`, `IntrinsicHeight`, `Baseline`, `Flex`, `Stack`, `Table` or `Wrap`, named as
//! the widget whose render object it is, or a `Line`: a box of a size and a baseline of its own,
//! what a line of text is without a font, that takes every point in it, or one of the boxes of
//! [`flutter_hit_corpus`](super::flutter_hit_corpus). A `Flex` child's slot carries `flex` and `fit`, a
//! `Stack` child's slot its insets and size, a `Table` child's slot its `alignment`. The answers
//! list the nodes in the order the case does: a node, then its children. A case whose layout FLUI
//! keeps apart from Flutter's on purpose says why in `departs` (ADR-0027).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset, Size};
use flui_objects::{
    AspectRatioFactor, CrossAxisAlignment, MainAxisAlignment, MainAxisSize, RenderAlign,
    RenderAspectRatio, RenderBaseline, RenderConstrainedBox, RenderFlex, RenderIntrinsicHeight,
    RenderIntrinsicWidth, RenderPadding, RenderStack, RenderTable, RenderWrap, StackFit, TrackSize,
    WrapAlignment, WrapCrossAlignment,
};
use flui_painting::Alignment;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::parent_data::{
    FlexFit, FlexParentData, StackParentData, TableCellParentData, TableCellVerticalAlignment,
};
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::{LayoutRun, RenderTester, TreeNode, box_node, inspect};
use flui_rendering::traits::TextBaseline;
use serde_json::{Map, Value};

use super::SizedBaselineProbe;

/// The cases, as the generator reads them.
const CASES: &str = include_str!("../fixtures/flutter-3.50.4/cases.json");

/// Where the generator writes Flutter's answers, below the crate's directory.
const ANSWERS: &str = "tests/fixtures/flutter-3.50.4/layout.json";

/// The path of `answers`, a file below the crate's directory: the run's `CARGO_MANIFEST_DIR`
/// first, which a nextest archive run on another machine sets to where the sources are, the
/// compiled-in path as the fallback.
fn answers_path(answers: &str) -> std::path::PathBuf {
    std::env::var_os("CARGO_MANIFEST_DIR")
        .map_or_else(
            || std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            std::path::PathBuf::from,
        )
        .join(answers)
}

/// The fewest cases the corpus holds. A floor on the count, not a claim about what the cases
/// cover: which values of each kind have a case is read in `cases.json`.
const FEWEST: usize = 60;

/// How far FLUI's number may be from Flutter's, in logical pixels: both lay out in `f64`, so
/// only the order of operations parts them.
const TOLERANCE: f64 = 1e-6;

/// The cases of `corpus`, a parsed `cases.json` or `layout.json`.
pub(super) fn cases(corpus: &Value) -> &[Value] {
    corpus["cases"]
        .as_array()
        .expect("a corpus holds a list of cases")
}

/// `value`'s number, read as an `f64`.
pub(super) fn number(value: &Value, field: &str) -> f64 {
    value[field]
        .as_f64()
        .unwrap_or_else(|| panic!("{field} is a number in {value}"))
}

/// `value`'s number, or `None` where it is absent or `null`.
pub(super) fn maybe(value: &Value, field: &str) -> Option<f64> {
    value.get(field).and_then(Value::as_f64)
}

/// `value`'s bound: a number, or infinity where it is `null`.
fn bound(value: &Value, field: &str) -> f64 {
    maybe(value, field).unwrap_or(f64::INFINITY)
}

/// `value`'s string field.
pub(super) fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} is a string in {value}"))
}

/// The constraints a case lays its tree out under.
pub(super) fn constraints(case: &Value) -> BoxConstraints {
    let c = &case["constraints"];
    BoxConstraints::new(
        number(c, "minWidth"),
        bound(c, "maxWidth"),
        number(c, "minHeight"),
        bound(c, "maxHeight"),
    )
}

/// The insets of a padding node: `EdgeInsets::new` takes them clockwise from the top, as CSS does.
pub(super) fn edges(node: &Value) -> EdgeInsets {
    EdgeInsets::new(
        number(node, "top"),
        number(node, "right"),
        number(node, "bottom"),
        number(node, "left"),
    )
}

/// The alignment `x` and `y` of a node.
pub(super) fn alignment(node: &Value, x: &str, y: &str) -> Alignment {
    Alignment::new(number(node, x), number(node, y))
}

fn main_axis_alignment(name: &str) -> MainAxisAlignment {
    match name {
        "start" => MainAxisAlignment::Start,
        "end" => MainAxisAlignment::End,
        "center" => MainAxisAlignment::Center,
        "spaceBetween" => MainAxisAlignment::SpaceBetween,
        "spaceAround" => MainAxisAlignment::SpaceAround,
        "spaceEvenly" => MainAxisAlignment::SpaceEvenly,
        other => panic!("no main axis alignment {other}"),
    }
}

fn cross_axis_alignment(name: &str) -> CrossAxisAlignment {
    match name {
        "start" => CrossAxisAlignment::Start,
        "end" => CrossAxisAlignment::End,
        "center" => CrossAxisAlignment::Center,
        "stretch" => CrossAxisAlignment::Stretch,
        "baseline" => CrossAxisAlignment::Baseline,
        other => panic!("no cross axis alignment {other}"),
    }
}

fn wrap_alignment(name: &str) -> WrapAlignment {
    match name {
        "start" => WrapAlignment::Start,
        "end" => WrapAlignment::End,
        "center" => WrapAlignment::Center,
        "spaceBetween" => WrapAlignment::SpaceBetween,
        "spaceAround" => WrapAlignment::SpaceAround,
        "spaceEvenly" => WrapAlignment::SpaceEvenly,
        other => panic!("no wrap alignment {other}"),
    }
}

fn wrap_cross_alignment(name: &str) -> WrapCrossAlignment {
    match name {
        "start" => WrapCrossAlignment::Start,
        "end" => WrapCrossAlignment::End,
        "center" => WrapCrossAlignment::Center,
        other => panic!("no wrap cross alignment {other}"),
    }
}

fn cell_alignment(name: &str) -> TableCellVerticalAlignment {
    match name {
        "top" => TableCellVerticalAlignment::Top,
        "middle" => TableCellVerticalAlignment::Middle,
        "bottom" => TableCellVerticalAlignment::Bottom,
        "baseline" => TableCellVerticalAlignment::Baseline,
        "fill" => TableCellVerticalAlignment::Fill,
        "intrinsicHeight" => TableCellVerticalAlignment::IntrinsicHeight,
        other => panic!("no alignment of a cell {other}"),
    }
}

/// The width of a table's column: one entry named for its kind.
fn track(width: &Value) -> TrackSize {
    let both = |field: &str| {
        let [a, b] = width[field].as_array().expect("two widths").as_slice() else {
            panic!("{field} is of two widths in {width}");
        };
        (track(a), track(b))
    };
    let (kind, value) = width
        .as_object()
        .and_then(|width| width.iter().next())
        .unwrap_or_else(|| panic!("a width names its kind: {width}"));
    let given = value.as_f64();
    match (kind.as_str(), given) {
        ("fixed", Some(extent)) => TrackSize::Fixed(extent),
        ("flex", Some(factor)) => TrackSize::Flex(factor),
        ("fraction", Some(fraction)) => TrackSize::Fraction(fraction),
        ("intrinsic", flex) => TrackSize::Intrinsic { flex },
        ("max", None) => {
            let (a, b) = both("max");
            TrackSize::max(a, b)
        }
        ("min", None) => {
            let (a, b) = both("min");
            TrackSize::min(a, b)
        }
        _ => panic!("no column width {width}"),
    }
}

/// The render box of `node` with its subtree, the render objects FLUI's widgets of those names
/// build.
pub(super) fn tree(node: &Value) -> TreeNode {
    let child = || node.get("child").map(tree);
    let with_child = |parent: TreeNode| match child() {
        Some(child) => parent.child(child),
        None => parent,
    };
    match text(node, "kind") {
        "Line" => box_node(SizedBaselineProbe {
            box_size: Size::new(number(node, "width"), number(node, "height")),
            alphabetic_offset: maybe(node, "baseline"),
        }),
        "Baseline" => with_child(box_node(Mounted::new(RenderBaseline::new(
            TextBaseline::Alphabetic,
            number(node, "baseline"),
        )))),
        "SizedBox" => with_child(box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::tight_for(maybe(node, "width"), maybe(node, "height")),
        )))),
        "ConstrainedBox" => with_child(box_node(Mounted::new(RenderConstrainedBox::new(
            BoxConstraints::new(
                number(node, "minWidth"),
                bound(node, "maxWidth"),
                number(node, "minHeight"),
                bound(node, "maxHeight"),
            ),
        )))),
        "Padding" => with_child(box_node(Mounted::new(RenderPadding::new(edges(node))))),
        "Align" => {
            let mut align = RenderAlign::new(alignment(node, "x", "y"));
            if let Some(factor) = maybe(node, "widthFactor") {
                align = align.with_width_factor(factor);
            }
            if let Some(factor) = maybe(node, "heightFactor") {
                align = align.with_height_factor(factor);
            }
            with_child(box_node(Mounted::new(align)))
        }
        "AspectRatio" => with_child(box_node(Mounted::new(RenderAspectRatio::new(
            AspectRatioFactor::try_new(number(node, "ratio"))
                .expect("a case's aspect ratio is finite and positive"),
        )))),
        "IntrinsicWidth" => with_child(box_node(Mounted::new(RenderIntrinsicWidth::new(
            maybe(node, "stepWidth"),
            maybe(node, "stepHeight"),
        )))),
        "IntrinsicHeight" => with_child(box_node(Mounted::new(RenderIntrinsicHeight::new()))),
        "Flex" => {
            let flex = match text(node, "direction") {
                "row" => RenderFlex::row(),
                "column" => RenderFlex::column(),
                other => panic!("no flex direction {other}"),
            }
            .with_main_axis_alignment(main_axis_alignment(text(node, "mainAxisAlignment")))
            .with_cross_axis_alignment(cross_axis_alignment(text(node, "crossAxisAlignment")))
            .with_main_axis_size(match text(node, "mainAxisSize") {
                "min" => MainAxisSize::Min,
                "max" => MainAxisSize::Max,
                other => panic!("no main axis size {other}"),
            })
            .with_text_baseline(TextBaseline::Alphabetic)
            .with_spacing(number(node, "spacing"));
            box_node(Mounted::new(flex)).children(slots(node).iter().map(|slot| {
                // The generator reads an absent fit as `FlexFit.loose`, `Flexible`'s default.
                let fit = match slot.get("fit").map(|_| text(slot, "fit")) {
                    Some("tight") => FlexFit::Tight,
                    Some("loose") | None => FlexFit::Loose,
                    Some(other) => panic!("no flex fit {other}"),
                };
                let factor = slot
                    .get("flex")
                    .and_then(Value::as_i64)
                    .map(|flex| i32::try_from(flex).expect("a case's flex factor fits an i32"));
                tree(&slot["child"]).with_flex_parent_data(FlexParentData::new(
                    Offset::ZERO,
                    factor,
                    fit,
                ))
            }))
        }
        "Stack" => {
            let stack = RenderStack::new()
                .with_alignment(alignment(node, "alignmentX", "alignmentY"))
                .with_fit(match text(node, "fit") {
                    "loose" => StackFit::Loose,
                    "expand" => StackFit::Expand,
                    "passthrough" => StackFit::Passthrough,
                    other => panic!("no stack fit {other}"),
                });
            box_node(Mounted::new(stack)).children(slots(node).iter().map(|slot| {
                let mut data = StackParentData::new();
                for (field, set) in [
                    ("left", StackParentData::with_left as fn(_, _) -> _),
                    ("top", StackParentData::with_top),
                    ("right", StackParentData::with_right),
                    ("bottom", StackParentData::with_bottom),
                    ("width", StackParentData::with_width),
                    ("height", StackParentData::with_height),
                ] {
                    if let Some(value) = maybe(slot, field) {
                        data = set(data, value);
                    }
                }
                tree(&slot["child"]).with_stack_parent_data(data)
            }))
        }
        "Table" => {
            let tracks = node["tracks"].as_array().expect("a table lists its tracks");
            let table = RenderTable::new(tracks.len())
                .with_column_widths(tracks.iter().map(track).enumerate().collect())
                .with_default_vertical_alignment(cell_alignment(text(node, "alignment")))
                .with_text_baseline(Some(TextBaseline::Alphabetic))
                .with_text_direction(match text(node, "textDirection") {
                    "ltr" => TextDirection::Ltr,
                    "rtl" => TextDirection::Rtl,
                    other => panic!("no text direction {other}"),
                });
            box_node(table).children(slots(node).iter().map(|slot| {
                let mut data = TableCellParentData::zero();
                if slot.get("alignment").is_some() {
                    data = data.with_alignment(cell_alignment(text(slot, "alignment")));
                }
                tree(&slot["child"]).with_table_parent_data(data)
            }))
        }
        "Wrap" => {
            let wrap = RenderWrap::new()
                .with_direction(match text(node, "direction") {
                    "horizontal" => flui_foundation::geometry::Axis::Horizontal,
                    "vertical" => flui_foundation::geometry::Axis::Vertical,
                    other => panic!("no wrap direction {other}"),
                })
                .with_spacing(number(node, "spacing"))
                .with_run_spacing(number(node, "runSpacing"))
                .with_alignment(wrap_alignment(text(node, "alignment")))
                .with_run_alignment(wrap_alignment(text(node, "runAlignment")))
                .with_cross_axis_alignment(wrap_cross_alignment(text(node, "crossAxisAlignment")));
            box_node(Mounted::new(wrap)).children(slots(node).iter().map(tree))
        }
        _ => with_child(super::flutter_hit_corpus::one_child_box(node)),
    }
}

/// The children of a multi-child node.
pub(super) fn slots(node: &Value) -> &[Value] {
    node["children"]
        .as_array()
        .expect("a multi-child node lists its children")
}

/// The offset from the root and the size of every node of `run`'s tree, a node before its
/// children: the order a case lists its nodes in.
fn layout(run: &LayoutRun) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    let mut pending = vec![(run.root(), Offset::ZERO, true)];
    while let Some((id, parent, is_root)) = pending.pop() {
        let owner = run.owner();
        let at = if is_root {
            Offset::ZERO
        } else {
            parent + inspect::render_offset(owner, id).expect("a laid-out node has an offset")
        };
        let size: Size = inspect::box_geometry(owner, id).expect("a laid-out box has a size");
        out.push([at.dx, at.dy, size.width, size.height]);
        let children = owner.render_tree().children(id);
        pending.extend(children.iter().rev().map(|&child| (child, at, false)));
    }
    out
}

/// The child nodes of `node`, as [`tree`] reads them: a `Flex` or `Stack` child is the node
/// in its slot, a `Wrap` child is the node itself.
fn child_nodes(node: &Value) -> Vec<&Value> {
    match text(node, "kind") {
        "Flex" | "Stack" | "Table" => slots(node).iter().map(|slot| &slot["child"]).collect(),
        "Wrap" => slots(node).iter().collect(),
        _ => node.get("child").into_iter().collect(),
    }
}

/// The nodes of a case's tree, a node before its children: the order its answers list them in.
pub(super) fn preorder(node: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    let mut pending = vec![node];
    while let Some(node) = pending.pop() {
        out.push(node);
        pending.extend(child_nodes(node).into_iter().rev());
    }
    out
}

/// FLUI's layout of `case`.
fn lay_out(case: &Value) -> Vec<[f64; 4]> {
    let run = RenderTester::mount(tree(&case["tree"]))
        .with_constraints(constraints(case))
        .run_layout();
    layout(&run)
}

/// Fails unless there are at least `fewest` cases, each named once.
pub(super) fn assert_names_each_case_once(cases: &[Value], fewest: usize) {
    assert!(
        cases.len() >= fewest,
        "{} cases, at least {fewest}",
        cases.len()
    );
    let mut names = cases
        .iter()
        .map(|case| text(case, "name"))
        .collect::<Vec<&str>>();
    names.sort_unstable();
    let count = names.len();
    names.dedup();
    assert_eq!(names.len(), count, "each case is named once");
}

/// The answers in the file `answers`, below the crate's directory.
pub(super) fn read_answers(answers: &str) -> Value {
    let path = answers_path(answers);
    let answers = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}; run generator/ (its README)", path.display()));
    serde_json::from_str(&answers).expect("the answers are JSON")
}

/// Holds `lay_out` of every case of `asked` to Flutter's answers in the file `answers`, below the
/// crate's directory: the same rows of numbers, or a reason in `departs` and other rows.
///
/// Fails if the file answers other cases, naming each case and row that differ from Flutter's, or
/// naming a case that says it departs and agrees.
pub(super) fn assert_parts_only_where_it_says<Row: AsRef<[f64]> + std::fmt::Debug>(
    asked: &Value,
    answers: &str,
    lay_out: impl Fn(&Value) -> Vec<Row>,
) {
    let file = answers;
    let answers = read_answers(file);
    let strip = |case: &Value| {
        let mut case: Map<String, Value> = case.as_object().cloned().expect("a case");
        case.remove("layout");
        Value::Object(case)
    };
    assert_eq!(
        cases(&answers).iter().map(strip).collect::<Vec<Value>>(),
        cases(asked).to_vec(),
        "{} answers the cases that are asked; run generator/ again",
        answers_path(file).display()
    );
    let agree = |theirs: &[f64], ours: &[f64]| {
        theirs.len() == ours.len()
            && theirs
                .iter()
                .zip(ours)
                .all(|(theirs, ours)| (theirs - ours).abs() <= TOLERANCE)
    };
    let mut differing = Vec::new();
    for case in cases(&answers) {
        let name = text(case, "name");
        let flutter = case["layout"]
            .as_array()
            .expect("an answered case holds its layout")
            .iter()
            .map(|row| {
                let numbers = row.as_array().expect("an answer is rows of numbers");
                numbers
                    .iter()
                    .map(|number| number.as_f64().expect("an answer is rows of numbers"))
                    .collect()
            })
            .collect::<Vec<Vec<f64>>>();
        let flui = lay_out(case);
        let mut parts = flutter
            .iter()
            .zip(&flui)
            .enumerate()
            .filter(|(_, (theirs, ours))| !agree(theirs, ours.as_ref()))
            .map(|(row, (theirs, ours))| format!("  row {row}: Flutter {theirs:?}, FLUI {ours:?}"))
            .collect::<Vec<String>>();
        if flutter.len() != flui.len() {
            parts.push(format!(
                "  Flutter answers {} rows, FLUI {}",
                flutter.len(),
                flui.len()
            ));
        }
        let departs = case.get("departs").and_then(Value::as_str);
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
        "{} case(s) part from Flutter 3.50.4:\n{}",
        differing.len(),
        differing.join("\n")
    );
}

/// Every case of the corpus builds the boxes it names and lays them out, one answer a node, and
/// the corpus holds at least [`FEWEST`] cases, each named once.
///
/// Fails if a case names a kind or a value FLUI's reader does not take, or leaves out a field it
/// reads, if a laid-out tree has another number of nodes than its case, if a padding's child
/// does not sit inside its four insets, or if a number is not finite.
#[test]
fn every_corpus_case_builds_its_boxes() {
    let corpus: Value = serde_json::from_str(CASES).expect("cases.json is JSON");
    let cases = cases(&corpus);
    assert_names_each_case_once(cases, FEWEST);
    for case in cases {
        let layout = lay_out(case);
        let tree = preorder(&case["tree"]);
        assert_eq!(layout.len(), tree.len(), "{}", text(case, "name"));
        // The reader's own check, whatever Flutter answers: a padding's child sits at its
        // left and top insets and the padding is its child grown by all four, so an edge read
        // into another field fails here.
        for (index, node) in tree.iter().enumerate() {
            if text(node, "kind") == "Padding" && node.get("child").is_some() {
                let ([x, y, width, height], [child_x, child_y, child_width, child_height]) =
                    (layout[index], layout[index + 1]);
                assert_eq!(
                    (
                        child_x - x,
                        child_y - y,
                        width - child_width - (child_x - x),
                        height - child_height - (child_y - y),
                    ),
                    (
                        number(node, "left"),
                        number(node, "top"),
                        number(node, "right"),
                        number(node, "bottom"),
                    ),
                    "{}: node {index}",
                    text(case, "name")
                );
            }
        }
        assert!(
            layout.iter().flatten().all(|value| value.is_finite()),
            "{}: {layout:?}",
            text(case, "name")
        );
    }
}

/// Every case of the corpus lays out as Flutter 3.50.4 does: each node at Flutter's offset from
/// the root and of Flutter's size; a case that departs from Flutter on purpose names why, and
/// still departs.
///
/// Fails naming each case, node and number that differ from Flutter's, or a case listed as
/// departing whose layout now agrees.
#[test]
fn every_corpus_case_lays_out_as_flutter_does() {
    let asked: Value = serde_json::from_str(CASES).expect("cases.json is JSON");
    assert_parts_only_where_it_says(&asked, ANSWERS, lay_out);
}

/// Every table of the corpus answers, before its layout, the size it is then laid out in: its
/// intrinsic height for a width and its dry layout are the laid-out height.
///
/// Fails if a query adds up a row in another way than the layout does. Flutter's own answers
/// cannot show it: its intrinsic height leaves the baselines out.
#[test]
fn every_table_of_the_corpus_answers_the_height_it_lays_out_in() {
    let corpus: Value = serde_json::from_str(CASES).expect("cases.json is JSON");
    let mut tables = 0;
    for case in cases(&corpus) {
        let trees = preorder(&case["tree"]);
        for table in trees
            .into_iter()
            .filter(|node| text(node, "kind") == "Table")
        {
            tables += 1;
            let offered = BoxConstraints::new(200.0, 200.0, 0.0, f64::INFINITY);
            let mut run = RenderTester::mount(tree(table))
                .with_constraints(offered)
                .run_layout();
            let root = run.root();
            let laid_out = layout(&run)[0][3];
            let owner = run.owner_mut();
            let dry = owner
                .box_dry_layout(root, offered)
                .expect("a table answers a dry layout");
            let asked =
                [IntrinsicDimension::MinHeight, IntrinsicDimension::MaxHeight].map(|dimension| {
                    owner
                        .box_intrinsic_dimension(root, dimension, 200.0)
                        .expect("a table answers its intrinsic height")
                });
            assert_eq!(
                (dry.height, asked),
                (laid_out, [laid_out; 2]),
                "{}",
                text(case, "name")
            );
        }
    }
    assert!(tables >= 10, "{tables} tables, at least 10");
}
