//! `inspect`: typed self-description through the public API (ADR-0242).
//!
//! The value-mapping and derive tables, the compact `Display` goldens with their round trips,
//! the outline renderer, typed access to a snapshot, and the structural diff. Zero allocation
//! for a counting sink is `tests/inspect_allocation.rs`, a target of its own because it
//! installs a counting allocator.

use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};
use std::time::Duration;

use flui_foundation::generation::{Count, SlotName};
use flui_foundation::geometry::{EdgeInsets, Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{
    Change, DebugField, DiffOptions, Field, FieldError, Fields, INSPECT_FAILED, Inspect, InspectId,
    InspectTree, Level, Link, Links, MatchError, Meta, NodePath, NodeView, OwnedValue, Plain, Rgba,
    SceneLayer, Seq, SharedObject, Sink, SnapshotError, SnapshotNode, SnapshotQuery, ToValue, Unit,
    Value, Variant, diff, kind_args_of, kind_of, module_of, render, snapshot,
};
use flui_foundation::{ElementId, RenderId, SemanticsId};

/// One received field: name, value text, level, unit and default text.
type Row = (String, String, Level, Option<Unit>, Option<String>);

/// Every field a sink receives, sequences as `[a, b]`.
#[derive(Default)]
struct Collected(Vec<Row>);

impl Sink for Collected {
    fn field(&mut self, field: Field<'_>) {
        self.0.push((
            field.name.to_owned(),
            field.value.to_string(),
            field.meta.level,
            field.meta.unit,
            field.meta.default.map(|value| value.to_string()),
        ));
    }

    fn seq(&mut self, name: &'static str, meta: Meta<'_>, items: &dyn Seq) {
        let mut texts = Vec::new();
        items.each(&mut |item| texts.push(item.to_string()));
        self.0.push((
            name.to_owned(),
            format!("[{}]", texts.join(", ")),
            meta.level,
            meta.unit,
            meta.default.map(|value| value.to_string()),
        ));
    }
}

fn collect(object: &dyn Inspect) -> Vec<Row> {
    let mut sink = Collected::default();
    object.inspect(&mut Fields::new(&mut sink));
    sink.0
}

fn names_and_values(object: &dyn Inspect) -> Vec<(String, String)> {
    collect(object)
        .into_iter()
        .map(|(name, value, ..)| (name, value))
        .collect()
}

/// The fixture id a test tree keys the node `name` names by: the tree resolves a link's name
/// as an owner does (ADR-0565 §4).
fn fixture_named(name: SlotName) -> RenderId {
    RenderId::fixture(name.slot(), name.count())
}

fn render_id(slot: u32) -> RenderId {
    RenderId::fixture(slot, flui_foundation::generation::Count::FIRST)
}

/// A row's field value, owned by the row.
trait Boxed {
    fn into_boxed(self) -> Box<dyn ToValue>;
}

impl<T: ToValue + 'static> Boxed for T {
    fn into_boxed(self) -> Box<dyn ToValue> {
        Box::new(self)
    }
}

#[test]
fn each_field_type_maps_to_its_value_and_compact_text() {
    let matrix = Matrix4::translation(4.0, 2.0, 0.0);
    let identity = Matrix4::identity();
    let rows: Vec<(&str, Box<dyn ToValue>, &str, &str)> = vec![
        ("bool", true.into_boxed(), "bool", "true"),
        ("i8", (-3_i8).into_boxed(), "int", "-3"),
        ("i64", i64::MIN.into_boxed(), "int", "-9223372036854775808"),
        ("isize", (-7_isize).into_boxed(), "int", "-7"),
        ("u8", 255_u8.into_boxed(), "uint", "255"),
        ("usize", 12_usize.into_boxed(), "uint", "12"),
        ("u64", u64::MAX.into_boxed(), "uint", "18446744073709551615"),
        ("f32", 0.5_f32.into_boxed(), "float", "0.5"),
        ("f64", 0.1_f64.into_boxed(), "float", "0.1"),
        ("str", "Save".into_boxed(), "str", "\"Save\""),
        (
            "String with quotes",
            String::from("a \"b\"").into_boxed(),
            "str",
            "\"a \\\"b\\\"\"",
        ),
        (
            "size",
            Size::new(360.0, 48.0).into_boxed(),
            "size",
            "360x48",
        ),
        (
            "offset",
            Offset::new(8.0, -8.5).into_boxed(),
            "offset",
            "@8,-8.5",
        ),
        (
            "rect",
            Rect::from_xywh(8.0, 8.0, 344.0, 32.0).into_boxed(),
            "rect",
            "8,8 344x32",
        ),
        (
            "uniform insets",
            EdgeInsets::all(8.0).into_boxed(),
            "edge_insets",
            "8",
        ),
        (
            "insets",
            EdgeInsets::new(8.0, 4.0, 8.0, 4.0).into_boxed(),
            "edge_insets",
            "8,4,8,4",
        ),
        (
            "opaque colour",
            Rgba::new(1.0, 0.5, 0.0, 1.0).into_boxed(),
            "color",
            "#FF8000",
        ),
        (
            "translucent colour",
            Rgba::new(0.0, 0.0, 1.0, 0.5).into_boxed(),
            "color",
            "#0000FF80",
        ),
        ("identity", identity.into_boxed(), "matrix", "identity"),
        (
            "matrix",
            matrix.into_boxed(),
            "matrix",
            "[1,0,0,0,0,1,0,0,0,0,1,0,4,2,0,1]",
        ),
        (
            "milliseconds",
            Duration::from_millis(16).into_boxed(),
            "duration",
            "16ms",
        ),
        (
            "microseconds",
            Duration::from_micros(16_667).into_boxed(),
            "duration",
            "16667us",
        ),
        (
            "nanoseconds",
            Duration::from_nanos(40).into_boxed(),
            "duration",
            "40ns",
        ),
        ("render link", render_id(12).into_boxed(), "link", "r12"),
        (
            "element link, later generation",
            ElementId::fixture(3, Count::try_from(NonZeroU32::new(2).unwrap()).unwrap())
                .into_boxed(),
            "link",
            "v3.2",
        ),
        (
            "layer link",
            scene_layer(4, 1, None, 7).into_boxed(),
            "link",
            "l7:4",
        ),
        (
            "layer entry, later generation",
            scene_layer(4, 2, Some(3), 7).into_boxed(),
            "link",
            "l7:4.2:3",
        ),
        (
            "semantics link",
            SemanticsId::new(7).into_boxed(),
            "link",
            "s7",
        ),
        (
            "axis",
            flui_foundation::geometry::Axis::Vertical.into_boxed(),
            "variant",
            "Vertical",
        ),
        ("some", Some(3_u32).into_boxed(), "uint", "3"),
        ("none", None::<u32>.into_boxed(), "none", "none"),
        ("boxed", Box::new(2.5_f64).into_boxed(), "float", "2.5"),
    ];
    let mut failures = Vec::new();
    for (row, object, kind, text) in rows {
        let value = object.to_value();
        if value.kind_name() != kind || value.to_string() != text {
            failures.push(format!(
                "{row}: expected {kind} `{text}`, got {} `{value}`",
                value.kind_name()
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn values_compare_by_value_and_debug_equals_nothing() {
    assert_eq!(Value::Float(1.0), 1.0_f64.to_value());
    assert_ne!(
        Value::Float(1.0),
        Value::Int(1),
        "kinds never compare equal"
    );
    assert_eq!(Value::Str("a"), String::from("a").to_value());
    let text = "same";
    #[expect(
        deprecated,
        reason = "the test checks that an untyped value equals nothing"
    )]
    let untyped = Value::Debug(DebugField::new(&text));
    assert_ne!(
        untyped, untyped,
        "an untyped value cannot be shown equal, even to itself"
    );
}

/// Shortest round-trip floats, with no exponent, so every number parses back to its bits.
const AWKWARD: [f64; 7] = [
    0.0,
    -8.5,
    0.300_000_000_000_000_04,
    1e-7,
    1e21,
    f64::MAX,
    123.456,
];

fn parse(text: &str) -> f64 {
    text.parse()
        .unwrap_or_else(|error| panic!("`{text}` is not a float: {error}"))
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits()
}

#[test]
fn geometry_text_parses_back_to_the_same_values() {
    for (index, &a) in AWKWARD.iter().enumerate() {
        let b = AWKWARD[(index + 3) % AWKWARD.len()];

        let size = Size::new(a, b).to_string();
        let (width, height) = size.split_once('x').expect("a size is `WxH`");
        assert!(
            same(parse(width), a) && same(parse(height), b),
            "size `{size}`"
        );

        let offset = Offset::new(a, b).to_string();
        let (dx, dy) = offset
            .strip_prefix('@')
            .and_then(|rest| rest.split_once(','))
            .expect("an offset is `@x,y`");
        assert!(
            same(parse(dx), a) && same(parse(dy), b),
            "offset `{offset}`"
        );

        // A rect keeps its corners, so its size is what the corners give (`1e21 + 2.5` is
        // `1e21`): the text must carry exactly that.
        let value = Rect::from_xywh(a, b, 4.0, 2.5);
        let rect = value.to_string();
        let (origin, extent) = rect.split_once(' ').expect("a rect is `x,y WxH`");
        let (x, y) = origin.split_once(',').expect("the origin is `x,y`");
        let (width, height) = extent.split_once('x').expect("the size is `WxH`");
        assert!(
            same(parse(x), value.left())
                && same(parse(y), value.top())
                && same(parse(width), value.width())
                && same(parse(height), value.height()),
            "rect `{rect}`"
        );

        let insets = EdgeInsets::new(a, b, a, 1.0).to_string();
        let parsed: Vec<f64> = insets.split(',').map(parse).collect();
        assert_eq!(parsed.len(), 4, "unequal insets print all four: `{insets}`");
        assert!(
            same(parsed[0], a) && same(parsed[1], b) && same(parsed[2], a) && same(parsed[3], 1.0),
            "insets `{insets}`"
        );
    }
}

#[test]
fn colour_and_duration_text_parse_back() {
    for bytes in [[0, 0, 0, 255], [255, 128, 1, 255], [16, 32, 48, 64]] {
        let colour = Rgba::new(
            f32::from(bytes[0]) / 255.0,
            f32::from(bytes[1]) / 255.0,
            f32::from(bytes[2]) / 255.0,
            f32::from(bytes[3]) / 255.0,
        );
        let text = colour.to_string();
        let hex = text.strip_prefix('#').expect("a colour starts with `#`");
        let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex");
        let alpha = if hex.len() == 8 { channel(6) } else { 255 };
        assert_eq!(
            [channel(0), channel(2), channel(4), alpha],
            bytes,
            "`{text}`"
        );
    }
    for duration in [
        Duration::from_millis(250),
        Duration::from_micros(1_500),
        Duration::from_nanos(16_666_667),
        Duration::ZERO,
    ] {
        let text = Value::Duration(duration).to_string();
        let (digits, scale) = if let Some(digits) = text.strip_suffix("ms") {
            (digits, 1_000_000)
        } else if let Some(digits) = text.strip_suffix("us") {
            (digits, 1_000)
        } else {
            (
                text.strip_suffix("ns").expect("a duration ends in a unit"),
                1,
            )
        };
        let nanos: u64 = digits.parse().expect("whole units");
        assert_eq!(Duration::from_nanos(nanos * scale), duration, "`{text}`");
    }
}

#[derive(Inspect)]
enum Fit {
    Contain,
    Cover,
}

#[derive(Inspect)]
enum Singleton {
    Only,
}

#[derive(Inspect)]
enum PaletteRole {
    Primary,
    #[expect(
        non_camel_case_types,
        reason = "tests that a raw-keyword variant reports its stripped identifier"
    )]
    r#type,
    Café,
    Surface,
}

#[derive(Inspect)]
enum Stage<const N: usize> {
    Warmup,
    Active,
    Cooldown,
}

#[derive(Inspect)]
struct Card {
    #[inspect(unit = logical_px)]
    padding: EdgeInsets,
    #[inspect(default = Fit::Contain)]
    fit: Fit,
    #[inspect(name = "type", level = detail)]
    r#type: &'static str,
    #[inspect(default)]
    flex: u32,
    #[inspect(skip)]
    _cache: Vec<u8>,
    #[inspect(with = describe_seconds, unit = seconds)]
    delay: Duration,
    #[inspect(debug)]
    opaque: Opaque,
    labels: Vec<&'static str>,
    tint: Option<Rgba>,
}

#[derive(Debug)]
struct Opaque(
    #[expect(
        dead_code,
        reason = "read only through `Debug`, which dead-code analysis ignores"
    )]
    u8,
);

fn describe_seconds(duration: &Duration) -> Value<'_> {
    Value::Float(duration.as_secs_f64())
}

#[derive(Inspect)]
struct Pair(#[inspect(unit = logical_px)] f64, &'static str);

#[derive(Inspect)]
struct Marker;

#[derive(Inspect)]
enum Shape {
    Circle {
        #[inspect(unit = logical_px)]
        radius: f64,
    },
    Line(Offset, Offset),
    Empty,
}

#[derive(Inspect)]
struct Wrap<T> {
    value: T,
    #[inspect(debug)]
    every: Vec<T>,
}

#[test]
fn the_derive_describes_every_shape_with_its_attributes() {
    let card = Card {
        padding: EdgeInsets::all(8.0),
        fit: Fit::Cover,
        r#type: "card",
        flex: 0,
        _cache: vec![1, 2, 3],
        delay: Duration::from_millis(1_500),
        opaque: Opaque(7),
        labels: vec!["a", "b"],
        tint: None,
    };
    assert_eq!(card.kind(), "Card");
    assert_eq!(
        collect(&card),
        vec![
            (
                "padding".into(),
                "8".into(),
                Level::Summary,
                Some(Unit::LogicalPx),
                None
            ),
            (
                "fit".into(),
                "Cover".into(),
                Level::Summary,
                None,
                Some("Contain".into())
            ),
            ("type".into(), "\"card\"".into(), Level::Detail, None, None),
            (
                "flex".into(),
                "0".into(),
                Level::Summary,
                None,
                Some("0".into())
            ),
            (
                "delay".into(),
                "1.5".into(),
                Level::Summary,
                Some(Unit::Seconds),
                None
            ),
            (
                "opaque".into(),
                "Opaque(7)".into(),
                Level::Summary,
                None,
                None
            ),
            (
                "labels".into(),
                "[\"a\", \"b\"]".into(),
                Level::Summary,
                None,
                None
            ),
            ("tint".into(), "none".into(), Level::Summary, None, None),
        ],
        "skip drops `_cache`; name, level, unit, default, with and debug apply"
    );

    let line = Shape::Line(Offset::ZERO, Offset::new(1.0, 2.0));
    type ShapeRow<'a> = (&'a str, &'a dyn Inspect, &'a str, Vec<(&'a str, &'a str)>);
    let rows: Vec<ShapeRow<'_>> = vec![
        (
            "tuple struct",
            &Pair(4.0, "x"),
            "Pair",
            vec![("0", "4"), ("1", "\"x\"")],
        ),
        ("unit struct", &Marker, "Marker", vec![]),
        (
            "struct variant",
            &Shape::Circle { radius: 2.0 },
            "Shape",
            vec![("variant", "Circle"), ("radius", "2")],
        ),
        (
            "tuple variant",
            &line,
            "Shape",
            vec![("variant", "Line"), ("0", "@0,0"), ("1", "@1,2")],
        ),
        (
            "unit variant",
            &Shape::Empty,
            "Shape",
            vec![("variant", "Empty")],
        ),
        (
            "fieldless enum",
            &Fit::Contain,
            "Fit",
            vec![("variant", "Contain")],
        ),
    ];
    for (row, object, kind, fields) in rows {
        assert_eq!(object.kind(), kind, "{row}");
        let expected: Vec<(String, String)> = fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect();
        assert_eq!(names_and_values(object), expected, "{row}");
    }

    assert_eq!(
        Fit::Cover.to_value(),
        Value::Variant {
            ty: "Fit",
            name: "Cover"
        },
        "a fieldless enum is also a value"
    );

    assert_eq!(
        (
            Singleton::Only.kind(),
            names_and_values(&Singleton::Only),
            Singleton::Only.to_value(),
        ),
        (
            "Singleton",
            vec![("variant".to_owned(), "Only".to_owned())],
            Value::Variant {
                ty: "Singleton",
                name: "Only",
            },
        ),
        "a single-variant fieldless enum describes its one variant"
    );

    for (role, expected) in [
        (PaletteRole::Primary, "Primary"),
        (PaletteRole::r#type, "type"),
        (PaletteRole::Café, "Café"),
        (PaletteRole::Surface, "Surface"),
    ] {
        assert_eq!(
            names_and_values(&role),
            vec![("variant".to_owned(), expected.to_owned())],
            "Inspect on {expected}"
        );
        assert_eq!(
            role.to_value(),
            Value::Variant {
                ty: "PaletteRole",
                name: expected,
            },
            "ToValue on {expected}"
        );
    }

    for (stage, expected) in [
        (Stage::<3>::Warmup, "Warmup"),
        (Stage::<3>::Active, "Active"),
        (Stage::<3>::Cooldown, "Cooldown"),
    ] {
        let mut stage_args = Vec::new();
        stage.kind_args(&mut |arg| stage_args.push(arg));
        assert_eq!(
            (
                stage.kind(),
                stage_args,
                names_and_values(&stage),
                stage.to_value(),
            ),
            (
                "Stage",
                vec!["3"],
                vec![("variant".to_owned(), expected.to_owned())],
                Value::Variant {
                    ty: "Stage",
                    name: expected,
                },
            ),
            "a const-generic fieldless enum delegates `Inspect` to `ToValue` and keeps its const arg"
        );
    }
}

#[test]
fn a_generic_kind_reports_its_type_arguments() {
    let wrap = Wrap {
        value: 3_u16,
        every: vec![1, 2],
    };
    let mut args = Vec::new();
    wrap.kind_args(&mut |arg| args.push(arg));
    assert_eq!((wrap.kind(), args), ("Wrap", vec!["u16"]));
    assert_eq!(
        names_and_values(&wrap),
        vec![
            ("value".to_owned(), "3".to_owned()),
            ("every".to_owned(), "[1, 2]".to_owned())
        ]
    );
    let mut none = Vec::new();
    Marker.kind_args(&mut |arg| none.push(arg));
    assert!(none.is_empty(), "a non-generic kind has no arguments");
}

/// A render-object stand-in that describes itself by hand.
struct Node {
    kind: &'static str,
    fields: Vec<(&'static str, f64, Option<Unit>, Option<f64>)>,
    text: Option<&'static str>,
    /// Panics after writing its fields, as a broken description does.
    panics: bool,
}

impl Inspect for Node {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        for (name, value, unit, default) in &self.fields {
            let mut field = out.field(name, value);
            if let Some(unit) = unit {
                field.unit(*unit);
            }
            if let Some(default) = default {
                field.default(default);
            }
        }
        if let Some(text) = self.text {
            out.field("text", text);
        }
        assert!(!self.panics, "{} cannot describe itself", self.kind);
    }
}

/// A tree of [`Node`]s keyed by render id, with each node's bounds and links.
struct Tree {
    root: Option<RenderId>,
    nodes: BTreeMap<RenderId, (Node, Option<Rect>, Links, Vec<RenderId>)>,
}

impl InspectTree for Tree {
    type Node = Node;

    fn root(&self) -> Option<InspectId> {
        self.root.map(InspectId::from)
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, Node>> {
        let Link::Render(name) = id.link() else {
            return None;
        };
        self.nodes
            .get(&fixture_named(name))
            .map(|(object, rect, links, _)| NodeView {
                object,
                rect: *rect,
                links: *links,
            })
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        let children = match id.link() {
            Link::Render(name) => self
                .nodes
                .get(&fixture_named(name))
                .map(|(.., children)| children.as_slice()),
            _ => None,
        };
        children
            .unwrap_or_default()
            .iter()
            .copied()
            .map(InspectId::from)
    }

    fn facts(&self, _: InspectId, out: &mut Fields<'_>) {
        out.field("attached", &true).level(Level::Debug);
    }
}

fn node(
    kind: &'static str,
    fields: Vec<(&'static str, f64, Option<Unit>, Option<f64>)>,
    text: Option<&'static str>,
) -> Node {
    Node {
        kind,
        fields,
        text,
        panics: false,
    }
}

/// `r1` RenderFlex(r2 RenderPadding(r3 RenderParagraph "Save"), r4 RenderParagraph "Cancel",
/// r5 RenderParagraph "Help").
fn sample(padding_left: f64) -> Tree {
    let px = Some(Unit::LogicalPx);
    let mut nodes = BTreeMap::new();
    nodes.insert(
        render_id(1),
        (
            node("RenderFlex", vec![("spacing", 0.0, px, Some(0.0))], None),
            Some(Rect::from_xywh(0.0, 0.0, 360.0, 48.0)),
            Links {
                element: Some(ElementId::new(10).name()),
                ..Links::default()
            },
            vec![render_id(2), render_id(4), render_id(5)],
        ),
    );
    nodes.insert(
        render_id(2),
        (
            node(
                "RenderPadding",
                vec![("left", padding_left, px, None)],
                None,
            ),
            Some(Rect::from_xywh(padding_left, 8.0, 344.0, 32.0)),
            Links::default(),
            vec![render_id(3)],
        ),
    );
    for (slot, text, x) in [(3, "Save", 0.0), (4, "Cancel", 200.0), (5, "Help", 300.0)] {
        nodes.insert(
            render_id(slot),
            (
                node("RenderParagraph", vec![], Some(text)),
                Some(Rect::from_xywh(x, 0.0, 40.0, 14.0)),
                Links {
                    semantics: Some(SemanticsId::new(slot as usize)),
                    ..Links::default()
                },
                vec![],
            ),
        );
    }
    Tree {
        root: Some(render_id(1)),
        nodes,
    }
}

fn whole(tree: &Tree) -> SnapshotNode {
    snapshot(tree, SnapshotQuery::default()).expect("the sample has a root")
}

#[test]
fn the_outline_shows_kind_id_fields_and_bounds_and_hides_defaults_at_summary() {
    let root = whole(&sample(8.0));
    let mut summary = String::new();
    render(&root, Level::Summary, &Plain, &mut summary).expect("a String accepts writes");
    assert_eq!(
        summary,
        "\
RenderFlex r1  0,0 360x48
  RenderPadding r2  left=8  8,8 344x32
    RenderParagraph r3  text=\"Save\"  0,0 40x14
  RenderParagraph r4  text=\"Cancel\"  200,0 40x14
  RenderParagraph r5  text=\"Help\"  300,0 40x14
"
    );
    assert_eq!(root.to_string(), summary, "`Display` is the plain summary");

    let mut debug = String::new();
    render(&root, Level::Debug, &Plain, &mut debug).expect("a String accepts writes");
    assert_eq!(
        debug.lines().next(),
        Some("RenderFlex r1  attached=true  spacing=0  0,0 360x48"),
        "debug shows the tree's facts and fields at their default"
    );

    let capped = snapshot(
        &sample(8.0),
        SnapshotQuery {
            max_depth: Some(1),
            max_nodes: NonZeroU32::new(3),
            level: Level::Summary,
            ..SnapshotQuery::default()
        },
    )
    .expect("the sample has a root");
    assert_eq!(
        capped.to_string(),
        "\
RenderFlex r1  0,0 360x48
  RenderPadding r2  left=8  8,8 344x32
    … 1 more
  RenderParagraph r4  text=\"Cancel\"  200,0 40x14
  … 1 more
"
    );
    assert_eq!(
        capped.fact("attached"),
        None,
        "a summary query keeps no debug fact"
    );
}

#[test]
fn a_snapshot_reads_fields_by_type_and_finds_nodes_by_link_and_kind() {
    let root = whole(&sample(8.0));
    let padding = root
        .find_by_kind("RenderPadding")
        .unique()
        .expect("one padding");
    assert_eq!(padding.get::<f64>("left"), Ok(8.0));
    assert_eq!(
        padding.get::<&str>("left"),
        Err(FieldError::WrongKind {
            kind: "RenderPadding",
            id: render_id(2).into(),
            name: "left".to_owned(),
            expected: "str",
            found: "float",
        })
    );
    assert_eq!(
        padding.get::<f64>("right"),
        Err(FieldError::Missing {
            kind: "RenderPadding",
            id: render_id(2).into(),
            name: "right".to_owned(),
        })
    );
    assert_eq!(padding.fact_as::<bool>("attached"), Ok(true));
    assert_eq!(
        padding.get::<bool>("attached"),
        Err(FieldError::Missing {
            kind: "RenderPadding",
            id: render_id(2).into(),
            name: "attached".to_owned(),
        }),
        "a fact is not one of the object's fields"
    );

    let help = root
        .find_by_link(Link::Semantics(SemanticsId::new(5)))
        .expect("the node linked to s5");
    assert_eq!(help.get::<&str>("text"), Ok("Help"));
    let by_id = root
        .find_by_link(Link::Render(render_id(4).name()))
        .expect("the node r4");
    assert_eq!(by_id.get::<&str>("text"), Ok("Cancel"));
    assert!(
        root.find_by_link(Link::Layer(scene_layer(1, 1, None, 1)))
            .is_none()
    );
    let flex = root
        .find_by_link(Link::Element(ElementId::new(10).name()))
        .expect("the element link");
    assert_eq!(flex.kind, "RenderFlex");

    match root.find_by_kind("RenderParagraph").unique() {
        Err(MatchError::Ambiguous { count, ids, .. }) => {
            assert_eq!(count, 3);
            assert_eq!(
                ids,
                vec![
                    InspectId::from(render_id(3)),
                    render_id(4).into(),
                    render_id(5).into()
                ],
                "matches come in tree order"
            );
        }
        other => panic!("three paragraphs are ambiguous, got {other:?}"),
    }
    assert!(matches!(
        root.find_by_kind("RenderImage").unique(),
        Err(MatchError::None { .. })
    ));
    assert_eq!(root.total_debug_fields(), 0);
}

#[test]
fn a_snapshot_counts_untyped_fields_and_keeps_sequences() {
    struct WithDebug;
    impl Inspect for WithDebug {
        fn kind(&self) -> &'static str {
            "WithDebug"
        }

        fn inspect(&self, out: &mut Fields<'_>) {
            #[expect(deprecated, reason = "the test describes a field by its `Debug` text")]
            out.value("opaque", Value::Debug(DebugField::new(&"x")));
            out.field("stops", &vec![0.0_f64, 0.5, 1.0]);
        }
    }
    struct One;
    impl InspectTree for One {
        type Node = WithDebug;

        fn root(&self) -> Option<InspectId> {
            Some(render_id(1).into())
        }

        fn node(&self, _: InspectId) -> Option<NodeView<'_, WithDebug>> {
            Some(NodeView {
                object: &WithDebug,
                rect: None,
                links: Links::default(),
            })
        }

        fn children(&self, _: InspectId) -> impl Iterator<Item = InspectId> + '_ {
            core::iter::empty()
        }
    }
    let root = snapshot(&One, SnapshotQuery::default()).expect("one node");
    assert_eq!(root.debug_fields, 1);
    assert_eq!(root.total_debug_fields(), 1);
    assert_eq!(
        root.get::<&[OwnedValue]>("stops"),
        Ok([
            OwnedValue::Float(0.0),
            OwnedValue::Float(0.5),
            OwnedValue::Float(1.0)
        ]
        .as_slice())
    );
    assert_eq!(
        root.to_string(),
        "WithDebug r1  opaque=\"x\"  stops=[0, 0.5, 1]\n"
    );
}

#[test]
fn a_query_from_a_missing_node_is_gone_and_an_empty_tree_is_empty() {
    let tree = sample(8.0);
    let missing = SnapshotQuery {
        root: Some(render_id(99).into()),
        ..SnapshotQuery::default()
    };
    assert_eq!(
        snapshot(&tree, missing),
        Err(SnapshotError::Gone(render_id(99).into()))
    );
    let empty = Tree {
        root: None,
        nodes: BTreeMap::new(),
    };
    assert_eq!(
        snapshot(&empty, SnapshotQuery::default()),
        Err(SnapshotError::Empty)
    );
}

#[test]
fn the_diff_reports_a_moved_node_with_its_delta_and_ignores_a_sub_tolerance_change() {
    let before = whole(&sample(8.0));
    let after = whole(&sample(12.0));
    let changes = diff(&before, &after, DiffOptions::default());
    assert_eq!(changes.len(), 2, "{changes:#?}");
    let moved = changes
        .iter()
        .find(|change| matches!(change, Change::Moved { .. }))
        .expect("the padding moved");
    let Change::Moved { node, .. } = moved else {
        unreachable!()
    };
    assert_eq!(
        (node.id, node.kind, node.path.as_slice()),
        (render_id(2).into(), "RenderPadding", [0].as_slice())
    );
    assert_eq!(moved.delta(), Some(Offset::new(4.0, 0.0)));
    assert!(changes.iter().any(|change| matches!(
        change,
        Change::Field {
            name: "left",
            from: Some(OwnedValue::Float(8.0)),
            to: Some(OwnedValue::Float(12.0)),
            ..
        }
    )));

    let nudged = whole(&sample(8.004));
    assert_eq!(
        diff(&before, &nudged, DiffOptions::default()),
        vec![],
        "0.004 px is under the default hundredth of a pixel"
    );
    assert_eq!(
        diff(&before, &nudged, DiffOptions::exact()).len(),
        2,
        "an exact diff sees the same nudge"
    );
}

/// The sample with the padding also describing a field named as the tree's fact.
/// Bounds that appear or disappear are a change, though neither side has a rect to move from.
///
/// Fails when the diff compares bounds only where both snapshots have them.
#[test]
fn the_diff_reports_bounds_that_appear_or_disappear() {
    let bounded = whole(&sample(8.0));
    let mut unbounded = bounded.clone();
    unbounded.rect = None;
    let rect = bounded.rect;
    for (before, after, from, to) in [
        (&bounded, &unbounded, rect, None),
        (&unbounded, &bounded, None, rect),
    ] {
        assert_eq!(
            diff(before, after, DiffOptions::default()),
            vec![Change::Bounds {
                node: NodePath {
                    id: bounded.id,
                    kind: bounded.kind,
                    path: Vec::new(),
                },
                from,
                to,
            }]
        );
    }
}

/// A node replaced by one of the same kind and other type arguments is a removal and an
/// addition, not the same node.
///
/// Fails when the diff pairs nodes by kind alone.
#[test]
fn the_diff_tells_kinds_apart_by_their_type_arguments() {
    let mut before = whole(&sample(8.0));
    before.kind_args = vec!["u8"];
    let mut after = before.clone();
    after.kind_args = vec!["String"];
    let changes = diff(&before, &after, DiffOptions::default());
    assert!(
        matches!(changes.as_slice(), [Change::Removed(_), Change::Added(_)]),
        "{changes:#?}"
    );
}

/// A description keeps infinity and NaN as the values they are: an unbounded maximum reads as
/// infinity, not as an absent field, and a NaN stays visible as the bug it usually is.
///
/// Fails when `Fields` replaces a non-finite number with an absent value.
#[test]
fn a_non_finite_number_is_described_as_itself() {
    for bad in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let padding = whole(&sample(bad));
        let padding = padding
            .find_by_kind("RenderPadding")
            .unique()
            .expect("the padding");
        let left = padding
            .fields
            .iter()
            .find(|field| field.name == "left")
            .expect("the field is listed");
        assert!(
            matches!(left.value, OwnedValue::Float(v) if v.to_bits() == bad.to_bits()),
            "{bad} reads as {:?}",
            left.value
        );
    }
    let finite = whole(&sample(8.0));
    assert_eq!(
        finite
            .find_by_kind("RenderPadding")
            .unique()
            .expect("the padding")
            .get::<f64>("left"),
        Ok(8.0)
    );
}

fn with_attached_field(value: f64) -> Tree {
    let mut tree = sample(8.0);
    tree.nodes
        .get_mut(&render_id(2))
        .expect("the padding")
        .0
        .fields
        .push(("attached", value, None, None));
    tree
}

/// A fact and an object's field of the same name read and diff apart: each accessor reads its
/// own list, and the diff pairs facts with facts and fields with fields.
///
/// Fails when the snapshot puts both in one list, where the first of the two answers for both
/// and an unchanged field diffs against the fact.
#[test]
fn a_fact_and_a_field_of_the_same_name_stay_apart() {
    let before = whole(&with_attached_field(1.0));
    let padding = before
        .find_by_kind("RenderPadding")
        .unique()
        .expect("one padding");
    assert_eq!(padding.get::<f64>("attached"), Ok(1.0));
    assert_eq!(padding.fact_as::<bool>("attached"), Ok(true));
    assert_eq!(padding.debug_fields, 0);

    let mut debug = String::new();
    render(padding, Level::Debug, &Plain, &mut debug).expect("a String accepts writes");
    assert!(
        debug.starts_with("RenderPadding r2  attached=true  left=8  attached=1  "),
        "facts, then fields: {debug}"
    );

    assert_eq!(
        diff(
            &before,
            &whole(&with_attached_field(1.0)),
            DiffOptions::exact()
        ),
        vec![],
        "an unchanged field is no change, whatever the fact of its name holds"
    );
    let changes = diff(
        &before,
        &whole(&with_attached_field(2.0)),
        DiffOptions::exact(),
    );
    assert!(
        matches!(
            changes.as_slice(),
            [Change::Field {
                name: "attached",
                from: Some(OwnedValue::Float(1.0)),
                to: Some(OwnedValue::Float(2.0)),
                ..
            }]
        ),
        "the field changed and the fact did not: {changes:#?}"
    );

    // A summary read leaves out the debug-level fact and keeps the field of its name.
    let summary = snapshot(
        &with_attached_field(1.0),
        SnapshotQuery {
            level: Level::Summary,
            ..SnapshotQuery::default()
        },
    )
    .expect("the sample has a root");
    let gone: Vec<_> = diff(&before, &summary, DiffOptions::exact())
        .into_iter()
        .filter(|change| {
            matches!(
                change,
                Change::Field {
                    name: "attached",
                    ..
                } | Change::Fact {
                    name: "attached",
                    ..
                }
            ) && change_path(change) == [0]
        })
        .collect();
    assert!(
        matches!(
            gone.as_slice(),
            [Change::Fact {
                name: "attached",
                from: Some(OwnedValue::Bool(true)),
                to: None,
                ..
            }]
        ),
        "the fact is gone, the field is not: {gone:#?}"
    );
}

/// The path of a field or fact change.
fn change_path(change: &Change) -> &[usize] {
    match change {
        Change::Field { node, .. } | Change::Fact { node, .. } => &node.path,
        _ => &[],
    }
}

#[test]
fn the_diff_matches_children_by_id_and_reports_additions_and_removals() {
    let before = whole(&sample(8.0));
    let mut tree = sample(8.0);
    // r4 leaves; r6 arrives at its position, so r5 keeps its id-matched pairing.
    tree.nodes.remove(&render_id(4));
    tree.nodes.insert(
        render_id(6),
        (
            node("RenderImage", vec![], None),
            Some(Rect::from_xywh(200.0, 0.0, 40.0, 14.0)),
            Links::default(),
            vec![],
        ),
    );
    tree.nodes.get_mut(&render_id(1)).expect("the root").3 =
        vec![render_id(2), render_id(6), render_id(5)];
    let after = whole(&tree);
    let changes = diff(&before, &after, DiffOptions::default());
    assert_eq!(changes.len(), 2, "{changes:#?}");
    assert!(changes.iter().any(|change| matches!(
        change,
        Change::Removed(node) if node.id == render_id(4).into() && node.path == [1]
    )));
    assert!(changes.iter().any(|change| matches!(
        change,
        Change::Added(node) if node.id == render_id(6).into() && node.kind == "RenderImage"
    )));
}

#[test]
fn a_variant_field_reads_as_its_names() {
    struct Holder;
    impl Inspect for Holder {
        fn kind(&self) -> &'static str {
            "Holder"
        }

        fn inspect(&self, out: &mut Fields<'_>) {
            out.field("fit", &Fit::Cover);
        }
    }
    struct One;
    impl InspectTree for One {
        type Node = Holder;

        fn root(&self) -> Option<InspectId> {
            Some(render_id(1).into())
        }

        fn node(&self, _: InspectId) -> Option<NodeView<'_, Holder>> {
            Some(NodeView {
                object: &Holder,
                rect: None,
                links: Links::default(),
            })
        }

        fn children(&self, _: InspectId) -> impl Iterator<Item = InspectId> + '_ {
            core::iter::empty()
        }
    }
    let root = snapshot(&One, SnapshotQuery::default()).expect("one node");
    assert_eq!(
        root.get::<Variant<'_>>("fit"),
        Ok(Variant {
            ty: "Fit",
            name: "Cover"
        })
    );
}

/// Erased nodes name their kind from the type name: the last path segment, with its module and its
/// type arguments reported apart.
#[test]
fn a_type_name_spells_its_module_kind_and_type_arguments() {
    let cases: [(&'static str, &str, &str, &[&str]); 5] = [
        ("Padding", "", "Padding", &[]),
        (
            "flui_widgets::basic::Padding",
            "flui_widgets::basic",
            "Padding",
            &[],
        ),
        ("a::Builder<b::C>", "a", "Builder", &["b::C"]),
        (
            "a::Map<b::K, c::V<d::W, e::X>>",
            "a",
            "Map",
            &["b::K", "c::V<d::W, e::X>"],
        ),
        (
            "a::F<fn(u8) -> u8, b::T>",
            "a",
            "F",
            &["fn(u8) -> u8", "b::T"],
        ),
    ];
    for (type_name, module, kind, args) in cases {
        assert_eq!(kind_of(type_name), kind, "{type_name}");
        assert_eq!(module_of(type_name), module, "{type_name}");
        let mut seen = Vec::new();
        kind_args_of(type_name, &mut |arg| seen.push(arg));
        assert_eq!(seen, args, "{type_name}");
    }
}

/// A one-node tree whose node holds two shared objects of one type, the second also its
/// field's default.
struct Holders {
    first: std::sync::Arc<u8>,
    second: std::sync::Arc<u8>,
}

impl Inspect for Holders {
    fn kind(&self) -> &'static str {
        "Holders"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.value(
            "first",
            Value::Shared(SharedObject::arc("Slot", &self.first)),
        );
        out.value(
            "second",
            Value::Shared(SharedObject::arc("Slot", &self.second)),
        )
        .default_value(Value::Shared(SharedObject::arc("Slot", &self.second)));
    }
}

impl InspectTree for Holders {
    type Node = Self;

    fn root(&self) -> Option<InspectId> {
        Some(InspectId::from(render_id(1)))
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, Self>> {
        (id == InspectId::from(render_id(1))).then_some(NodeView {
            object: self,
            rect: None,
            links: Links::default(),
        })
    }

    fn children(&self, _: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        core::iter::empty()
    }
}

/// A shared field's default is numbered with the rest of the snapshot, so a field that holds
/// its default reads as default even when an earlier object of its type took `#1`.
///
/// Fails when the default is numbered on its own, which makes it `Slot#1` against the
/// field's `Slot#2`.
#[test]
fn a_shared_default_is_numbered_with_the_snapshot() {
    let holders = Holders {
        first: std::sync::Arc::new(1),
        second: std::sync::Arc::new(2),
    };
    let root = snapshot(&holders, SnapshotQuery::default()).expect("one root");
    let second = root.field("second").expect("reported");
    assert_eq!(second.value.to_string(), "Slot#2");
    assert!(second.is_default(), "{second:?}");
    assert!(!root.field("first").expect("reported").is_default());
}

#[derive(Inspect)]
struct Columns<const N: usize> {
    gap: f64,
}

/// A kind with a const parameter reports its value, so `Columns<2>` and `Columns<3>` are
/// different kinds to `diff`.
///
/// Fails when only type parameters are reported, which leaves a const-generic kind with no
/// arguments.
#[test]
fn a_const_generic_kind_reports_its_value() {
    let args = |object: &dyn Inspect| {
        let mut args = Vec::new();
        object.kind_args(&mut |arg| args.push(arg));
        args
    };
    assert_eq!(args(&Columns::<2> { gap: 8.0 }), ["2"]);
    assert_eq!(args(&Columns::<3> { gap: 8.0 }), ["3"]);
}

/// A node whose description panics keeps the fields it wrote and records the panic as its field,
/// not as a fact the tree knows of it, and the walk goes on to its children and siblings.
///
/// Fails without the containment, where the panic escapes `snapshot` and no snapshot is taken,
/// or if the panic is recorded as a fact.
#[test]
fn a_panicking_description_is_recorded_on_its_node_and_the_walk_goes_on() {
    let mut tree = sample(8.0);
    tree.nodes
        .get_mut(&render_id(2))
        .expect("the sample has r2")
        .0
        .panics = true;
    let root = whole(&tree);

    let padding = root
        .find_by_link(Link::Render(render_id(2).name()))
        .expect("r2 is still taken");
    assert_eq!(
        padding.get::<&str>(INSPECT_FAILED),
        Ok("RenderPadding cannot describe itself")
    );
    assert_eq!(
        padding.fact(INSPECT_FAILED),
        None,
        "the object's panic is not the tree's"
    );
    assert_eq!(
        padding.get::<f64>("left"),
        Ok(8.0),
        "written before the panic"
    );
    assert_eq!(padding.children.len(), 1, "its child is still taken");
    assert_eq!(root.children.len(), 3, "its siblings are still taken");
    assert_eq!(
        root.field(INSPECT_FAILED),
        None,
        "only the node that panicked records it"
    );
}

/// The sample as a tree that cannot say what it knows of one node.
struct Reticent<'a>(&'a Tree, RenderId);

impl InspectTree for Reticent<'_> {
    type Node = Node;

    fn root(&self) -> Option<InspectId> {
        self.0.root()
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, Node>> {
        self.0.node(id)
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        self.0.children(id)
    }

    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        self.0.facts(id, out);
        assert!(
            id != InspectId::from(self.1),
            "the tree lost what it knew of the node"
        );
    }
}

/// A node whose facts the tree panics over keeps the facts written before the panic and
/// records it, still describes itself, and the walk goes on to its children and siblings. A
/// fact runs code the tree does not own: one that holds a `Debug` value formats it, and a
/// render object writes what its layout computed through the tree.
///
/// Fails without the containment, where the panic escapes `snapshot` and no snapshot is taken,
/// or if one containment holds both, where the node loses its own fields with the tree's.
#[test]
fn a_panic_over_a_node_s_facts_is_recorded_on_that_node_and_the_walk_goes_on() {
    let tree = sample(8.0);
    let root = snapshot(&Reticent(&tree, render_id(2)), SnapshotQuery::default())
        .expect("the sample has a root");

    let padding = root
        .find_by_link(Link::Render(render_id(2).name()))
        .expect("r2 is still taken");
    assert_eq!(
        padding.fact_as::<&str>(INSPECT_FAILED),
        Ok("the tree lost what it knew of the node")
    );
    assert_eq!(
        padding.fact_as::<bool>("attached"),
        Ok(true),
        "written before the panic"
    );
    assert_eq!(
        padding.get::<f64>("left"),
        Ok(8.0),
        "the object describes itself after the tree's panic"
    );
    assert_eq!(
        padding.fact("left"),
        None,
        "the object's own field is not taken for a fact"
    );
    assert_eq!(padding.children.len(), 1, "its child is still taken");
    assert_eq!(root.children.len(), 3, "its siblings are still taken");
    assert_eq!(root.fact(INSPECT_FAILED), None);
    assert_eq!(
        root.get::<f64>("spacing"),
        Ok(0.0),
        "a node whose facts were written describes itself after them"
    );
    assert_eq!(root.fact_as::<bool>("attached"), Ok(true));
}

/// When the tree and then the object panic over one node, each panic is recorded once, with
/// the part it cut short: the tree's as a fact, the object's as a field.
///
/// Fails if one panic is lost, or if either is recorded with the other's part.
#[test]
fn a_node_whose_facts_and_description_both_panic_records_each_with_its_part() {
    let mut tree = sample(8.0);
    tree.nodes
        .get_mut(&render_id(2))
        .expect("the sample has r2")
        .0
        .panics = true;
    let root = snapshot(&Reticent(&tree, render_id(2)), SnapshotQuery::default())
        .expect("the sample has a root");

    let padding = root
        .find_by_link(Link::Render(render_id(2).name()))
        .expect("r2 is still taken");
    let failures = |part: &[flui_foundation::inspect::OwnedField]| {
        part.iter()
            .filter(|field| field.name == INSPECT_FAILED)
            .count()
    };
    assert_eq!(
        (failures(&padding.facts), failures(&padding.fields)),
        (1, 1),
        "one failure a part"
    );
    assert_eq!(
        padding.fact_as::<&str>(INSPECT_FAILED),
        Ok("the tree lost what it knew of the node")
    );
    assert_eq!(
        padding.get::<&str>(INSPECT_FAILED),
        Ok("RenderPadding cannot describe itself")
    );
    assert_eq!(
        padding.get::<f64>("left"),
        Ok(8.0),
        "the object's fields written before its own panic"
    );
}

/// A link reads back as the text that printed it, and text that
/// is not one spelling of a node is refused.
#[test]
fn a_link_prints_and_parses_as_one_text() {
    let layer = Link::Layer(scene_layer(4, 2, Some(3), 37));
    let node = Link::Layer(scene_layer(0, 1, None, 1));
    let links = [
        (Link::Element(render_name(3, 2)), "v3.2"),
        (Link::Element(render_name(12, 1)), "v12"),
        (Link::Render(render_name(12, 4)), "r12.4"),
        (layer, "l37:4.2:3"),
        (node, "l1:0"),
        (Link::Semantics(SemanticsId::new(7)), "s7"),
    ];
    for (link, text) in links {
        assert_eq!(link.to_string(), text);
        assert_eq!(text.parse::<Link>(), Ok(link), "{text}");
    }

    for text in [
        "",
        "x3",
        "v",
        "v.2",
        "v3.",
        "v3.0",
        "v3.1",
        "v-3",
        "v3.2.1",
        "s7.2",
        "l0",
        "l0:0",
        "l01:0",
        "l1:0:",
        "l1:0:01",
        "l1:0.1",
        "l0@1",
        "l1:0:1:1",
        "s0",
        "v99999999999",
        "v03",
        "r012",
        "r12.02",
        "r12.1",
        " v3",
    ] {
        assert!(text.parse::<Link>().is_err(), "`{text}` is not a link");
    }
}

/// A render link names a slot and a count, and the text a link prints parses back to that link,
/// at the widest slot and count a sealed key holds too.
#[test]
fn a_parsed_render_link_equals_the_link_that_printed_it() {
    let last_slot = (1 << 26) - 1;
    let last_count = (1 << 25) - 1;
    for (slot, count, text) in [
        (0, 1, "r0".to_owned()),
        (12, 4, "r12.4".to_owned()),
        (last_slot, 1, format!("r{last_slot}")),
        (1, last_count, format!("r1.{last_count}")),
        (last_slot, last_count, format!("r{last_slot}.{last_count}")),
    ] {
        let link = Link::Render(render_name(slot, count));
        assert_eq!(link.to_string(), text);
        assert_eq!(text.parse::<Link>(), Ok(link), "{text}");
    }
}

/// A render link past the slot or the count a sealed key holds names no render object, and is
/// refused rather than clamped (ADR-0565 §4).
#[test]
fn a_link_refuses_a_count_no_name_carries() {
    let past_slot = 1u64 << 26;
    let past_count = 1u64 << 25;
    for text in [
        format!("r{past_slot}"),
        format!("r{past_slot}.2"),
        format!("r1.{past_count}"),
        format!("r0.{}", u64::from(u32::MAX) + 1),
        format!("r{}", u64::from(u32::MAX) + 1),
    ] {
        assert!(
            text.parse::<Link>().is_err(),
            "`{text}` names no render object"
        );
    }
}

fn render_name(slot: u32, count: u32) -> SlotName {
    let count = Count::try_from(NonZeroU32::new(count).expect("a count is not zero"))
        .expect("a fixture count is within its width");
    SlotName::new(slot, count).expect("a fixture slot is within its width")
}

fn nz32(n: u32) -> flui_foundation::generation::Generation {
    flui_foundation::generation::Generation::try_from(
        NonZeroU32::new(n).expect("a generation is not zero"),
    )
    .expect("a fixture generation leaves the reserved bit clear")
}

/// A positioned value states its unit, and the diff compares it within that unit's tolerance: a
/// change of a hundredth of a fraction is a change, a change of a hundredth of a pixel is not.
///
/// Fails when a compound value is always compared in pixels, which hides an alignment moving by
/// half a percent of the free space.
#[test]
fn a_compound_value_is_compared_within_the_tolerance_of_its_unit() {
    let with = |x: f64, unit: Unit| {
        let mut root = whole(&sample(8.0));
        root.fields.push(flui_foundation::inspect::OwnedField {
            name: "position",
            value: OwnedValue::Offset(Offset::new(x, 0.0)),
            level: Level::Summary,
            unit: Some(unit),
            default: None,
        });
        root
    };
    let fraction = |x| with(x, Unit::Fraction);
    assert_eq!(
        diff(&fraction(0.0), &fraction(0.005), DiffOptions::default()).len(),
        1,
        "half a percent of the free space is a change"
    );
    assert_eq!(
        diff(&fraction(0.0), &fraction(1e-9), DiffOptions::default()),
        vec![],
        "a billionth is not"
    );
    let pixels = |x| with(x, Unit::LogicalPx);
    assert_eq!(
        diff(&pixels(0.0), &pixels(0.005), DiffOptions::default()),
        vec![],
        "half a hundredth of a pixel is not a change"
    );
}

/// Entry `entry` of the node at `slot` and `generation` of scene `scene`, or the node itself.
fn scene_layer(slot: u32, generation: u32, entry: Option<u32>, scene: u64) -> SceneLayer {
    SceneLayer {
        scene: NonZeroU64::new(scene).expect("a fixture scene is not zero"),
        slot,
        generation: nz32(generation),
        entry,
    }
}

// Functions of this file named as the derive names its own `Fields` parameter and a variant's
// first binding: an attribute's expression that names them means these.
fn out(level: &f64) -> Value<'_> {
    Value::Float(*level)
}

fn field_0() -> f64 {
    0.25
}

#[derive(Inspect)]
enum Gauge {
    Level(#[inspect(with = out, default = field_0())] f64),
}

#[test]
fn an_attributes_expression_names_the_authors_items_not_the_derives_locals() {
    let rows = collect(&Gauge::Level(0.5));
    let (name, value, _, _, default) = rows.last().expect("the variant's one field is described");
    assert_eq!(
        (name.as_str(), value.as_str(), default.as_deref()),
        ("0", "0.5", Some("0.25"))
    );
}

#[test]
fn diffing_reordered_hundreds_of_children_pairs_every_id() {
    let make_tree = |ids: Vec<u32>, moved_id: u32, moved_x: f64| {
        let children = ids
            .into_iter()
            .map(|id| SnapshotNode {
                id: RenderId::fixture(id, flui_foundation::generation::Count::FIRST).into(),
                kind: "Row",
                kind_args: Vec::new(),
                facts: Vec::new(),
                fields: Vec::new(),
                rect: Some(Rect::from_xywh(
                    if id == moved_id {
                        moved_x
                    } else {
                        f64::from(id)
                    },
                    0.0,
                    10.0,
                    10.0,
                )),
                links: Links::default(),
                children: Vec::new(),
                omitted_children: 0,
                debug_fields: 0,
            })
            .collect();
        SnapshotNode {
            id: RenderId::fixture(9999, flui_foundation::generation::Count::FIRST).into(),
            kind: "Root",
            kind_args: Vec::new(),
            facts: Vec::new(),
            fields: Vec::new(),
            rect: None,
            links: Links::default(),
            children,
            omitted_children: 0,
            debug_fields: 0,
        }
    };

    let before = make_tree((1..=200).collect(), 77, 77.0);
    let after = make_tree((1..=200).rev().collect(), 77, 500.0);
    let changes = diff(&before, &after, DiffOptions::default());
    assert_eq!(
        changes.len(),
        1,
        "only id 77 moved across 200 reordered children"
    );
    match &changes[0] {
        Change::Moved { node, .. } => {
            assert_eq!(
                node.id,
                RenderId::fixture(77, flui_foundation::generation::Count::FIRST).into()
            );
            assert_eq!(node.path, vec![200 - 77]);
        }
        other => panic!("expected Change::Moved, got {other:?}"),
    }
}
