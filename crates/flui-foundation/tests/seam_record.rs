//! The text of a seam's record (`flui_foundation::testing::seam`, ADR-0406 §1): a node a
//! line, nothing a process mints, and a value whole and on its line.

use std::fmt;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::generation::Count;
use flui_foundation::inspect::{
    DebugField, Fields, INSPECT_FAILED, Inspect, InspectId, InspectTree, Level, Link, Links,
    NodeView, Rgba, SharedObject, Value,
};
use flui_foundation::testing::seam::{Names, NodeDetails, Record};

fn render(slot: u32) -> RenderId {
    RenderId::fixture(slot, Count::FIRST)
}

/// A node that writes the fields its test gives it.
struct Node {
    kind: &'static str,
    args: &'static [&'static str],
    write: fn(&mut Fields<'_>),
}

impl Node {
    fn new(kind: &'static str, write: fn(&mut Fields<'_>)) -> Self {
        Self {
            kind,
            args: &[],
            write,
        }
    }
}

impl Inspect for Node {
    fn kind(&self) -> &'static str {
        self.kind
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        self.args.iter().copied().for_each(args);
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        (self.write)(out);
    }
}

/// Nodes by slot, each with the slots of its children; a child slot past the end is one the
/// tree names and does not hold.
struct Tree<N = Node>(Vec<(N, Vec<u32>)>);

impl<N> Tree<N> {
    fn held(&self, id: InspectId) -> Option<&(N, Vec<u32>)> {
        match id.link() {
            Link::Render(name) => self.0.get(name.slot() as usize),
            _ => None,
        }
    }
}

impl<N: Inspect> InspectTree for Tree<N> {
    type Node = N;

    fn root(&self) -> Option<InspectId> {
        (!self.0.is_empty()).then(|| InspectId::from(render(0)))
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, N>> {
        self.held(id).map(|(object, _)| NodeView {
            object,
            rect: None,
            links: Links::default(),
        })
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        self.held(id)
            .map_or_default(|(_, children)| children.as_slice())
            .iter()
            .map(|slot| InspectId::from(render(*slot)))
    }

    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        if let Link::Render(name) = id.link() {
            out.field("slot", &name.slot());
            out.field("owed", &true);
        }
    }
}

fn nothing(_: &mut Fields<'_>) {}

fn extent(out: &mut Fields<'_>) {
    out.field("extent", &(0.1_f64 + 0.2));
    out.field("label", "two\nlines");
}

/// A tree prints a node a line in tree order, indented by depth from the depth it was given,
/// with the facts and fields the caller keeps. A node the tree names and does not hold, its
/// root included, is left out with what is under it.
///
/// Fails if a line carries an id, if the walk leaves tree order or loses a depth, if a fact
/// the caller did not keep is printed, or if a node the tree does not hold gets a line.
#[test]
fn a_tree_prints_a_node_a_line_in_tree_order() {
    // 0 Row<A, B>(1 Gap(3 Leaf), 9 nothing held, 2 Gap)
    let mut row = Node::new("Row", nothing);
    row.args = &["A", "B"];
    let tree = Tree(vec![
        (row, vec![1, 9, 2]),
        (Node::new("Gap", extent), vec![3]),
        (Node::new("Gap", extent), vec![]),
        (Node::new("Leaf", nothing), vec![]),
    ]);

    let mut record = Record::new();
    record.tree(
        2,
        &tree,
        NodeDetails::kind()
            .facts(Names::Only(&["slot"]))
            .fields(Names::All),
    );
    assert_eq!(
        record.finish(),
        concat!(
            "    Row<A, B>  slot=0\n",
            "      Gap  slot=1  extent=0.30000000000000004  label=\"two\\nlines\"\n",
            "        Leaf  slot=3\n",
            "      Gap  slot=2  extent=0.30000000000000004  label=\"two\\nlines\"\n",
        )
    );
    // The kind alone.
    let mut kinds = Record::new();
    kinds.tree(0, &tree, NodeDetails::kind());
    assert_eq!(kinds.finish(), "Row<A, B>\n  Gap\n    Leaf\n  Gap\n");

    let nothing_held = Tree::<Node>(Vec::new());
    let mut empty = Record::new();
    empty.tree(0, &nothing_held, NodeDetails::kind());
    assert_eq!(empty.finish(), "");

    let mut uprooted = Record::new();
    uprooted.tree(0, &Uprooted, NodeDetails::kind());
    uprooted.line(0, format_args!("after"));
    assert_eq!(
        uprooted.finish(),
        "after\n",
        "a root the tree names and does not hold has no line"
    );
}

/// A tree that names a root it does not hold.
struct Uprooted;

impl InspectTree for Uprooted {
    type Node = Node;

    fn root(&self) -> Option<InspectId> {
        Some(InspectId::from(render(0)))
    }

    fn node(&self, _: InspectId) -> Option<NodeView<'_, Node>> {
        None
    }

    fn children(&self, _: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        core::iter::empty()
    }

    fn facts(&self, _: InspectId, _: &mut Fields<'_>) {}
}

/// Writes a line feed and a carriage return in its `Debug`.
struct Broken;

impl fmt::Debug for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("first\nsecond\rthird")
    }
}

fn broken(out: &mut Fields<'_>) {
    #[expect(deprecated, reason = "the case is a value that only has `Debug`")]
    out.value("shape", Value::Debug(DebugField::new(&Broken)));
    out.field("sides", &vec![3_u32, 4]);
    out.field("absent", &None::<u32>);
}

/// A value never starts a line: a line break a `Debug` writes, or the text of a line the
/// caller writes, is escaped; a sequence prints its items in brackets.
///
/// Fails if a record of one node has more than one line.
#[test]
fn a_value_stays_on_its_line() {
    let shape = Node::new("Shape", broken);
    let mut record = Record::new();
    record.node(1, &shape, NodeDetails::kind().fields(Names::All));
    record.line(0, format_args!("said\r\n{}", "so"));
    assert_eq!(
        record.finish(),
        "  Shape  shape=first\\nsecond\\rthird  sides=[3, 4]  absent=none\nsaid\\r\\nso\n"
    );
}

/// A link the process minted `id` for.
fn link(id: u64) -> SharedObject<'static> {
    SharedObject::minted("Link", id)
}

/// A texture the process minted `id` for.
fn texture(id: u64) -> SharedObject<'static> {
    SharedObject::minted("Texture", id)
}

fn linked(out: &mut Fields<'_>) {
    out.field("painter", &render(41));
    out.field("children", &vec![render(42), render(43)]);
    out.value("link", Value::Shared(link(7)));
    out.value("texture", Value::Shared(texture(7)));
    out.field("extent", &2.5_f64).level(Level::Debug);
}

fn relinked(out: &mut Fields<'_>) {
    out.value("link", Value::Shared(link(900)));
    out.value("texture", Value::Shared(texture(55)));
    out.field("content", &12_u64);
}

/// Nothing a process minted is printed. A field that links another tree prints its name
/// alone, and in a sequence a mark an item. An identity the process minted prints as its type
/// and the order it was first met in among those of its type, across the whole record, so the
/// same identity reads the same on two nodes and two identities read apart, and each type
/// numbers apart. A line the caller writes names one by the number a node's field gives it.
///
/// Fails if a link's id or a minted value reaches the text, if the numbering starts over on
/// the next node, if two types share one numbering, or if `Except` keeps a field it names.
#[test]
fn an_identity_prints_as_where_it_was_met() {
    let kept = NodeDetails::kind().fields(Names::Except(&["content"]));
    let nodes = [
        Node::new("Leader", linked),
        Node::new("Follower", relinked),
        Node::new("Leader", linked),
    ];
    let mut record = Record::new();
    record.node(0, &nodes[0], kept);
    record.node(0, &nodes[1], kept);
    record.node(0, &nodes[2], kept);
    // A type numbers apart, though the process gave one of its identities a number a link has,
    // and an identity already met keeps its number on a line the caller writes.
    let numbers = [55, 7, 5].map(|id| record.number(texture(id)).get());
    assert_eq!(numbers, [2, 1, 3]);
    assert_eq!(
        record.number(link(900)).get(),
        2,
        "the second link the record met"
    );
    assert_eq!(
        record.finish(),
        concat!(
            "Leader  painter  children=[_, _]  link=Link#1  texture=Texture#1  extent=2.5\n",
            "Follower  link=Link#2  texture=Texture#2\n",
            "Leader  painter  children=[_, _]  link=Link#1  texture=Texture#1  extent=2.5\n",
        )
    );
}

/// An object named by its address and one named by an id the process minted are two objects,
/// though the id equals the address and both carry one type.
///
/// Fails if the numbering keys a shared object by its type and a bare number.
#[test]
fn an_address_and_a_minted_id_never_name_one_object() {
    let object = Arc::new(0_u8);
    let address = Arc::as_ptr(&object).addr() as u64;
    let mut record = Record::new();
    let by_address = record.number(SharedObject::arc("Link", &object));
    let by_id = record.number(link(address));
    assert_ne!(by_address, by_id);
    assert_eq!(
        record.number(SharedObject::arc("Link", &object)),
        by_address
    );
}

fn tinted(out: &mut Fields<'_>) {
    out.field("tint", &Rgba::new(1.0, 0.5, 0.0, 0.5));
}

fn tinted_a_hair_more(out: &mut Fields<'_>) {
    out.field("tint", &Rgba::new(1.0, 0.5, 0.0, 0.502));
    out.field("tints", &vec![Rgba::new(0.0, 0.0, 0.0, 0.25)]);
}

/// A colour prints the channels it holds. Its `Display` rounds each to a byte, so two colours
/// under one byte apart would read alike in the record of the object that holds them and apart
/// in the commands painted with them.
///
/// Fails if a colour prints as `#RRGGBBAA`.
#[test]
fn a_colour_prints_the_channels_it_holds() {
    let nodes = [
        Node::new("Box", tinted),
        Node::new("Box", tinted_a_hair_more),
    ];
    let mut record = Record::new();
    record.node(0, &nodes[0], NodeDetails::kind().fields(Names::All));
    record.node(0, &nodes[1], NodeDetails::kind().fields(Names::All));
    assert_eq!(
        record.finish(),
        concat!(
            "Box  tint=rgba(1, 0.5, 0, 0.5)\n",
            "Box  tint=rgba(1, 0.5, 0, 0.502)  tints=[rgba(0, 0, 0, 0.25)]\n",
        )
    );
}

/// A node that holds an object others may hold too.
struct Grouped(Arc<u8>);

impl Inspect for Grouped {
    fn kind(&self) -> &'static str {
        "Grouped"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.value("group", Value::Shared(SharedObject::arc("Group", &self.0)));
    }
}

/// An object nodes share prints as its type and its number among the objects of that type the
/// record met, whether a node came from a tree or was written alone: two nodes that hold one
/// object read as holding one, and two equal objects read apart.
///
/// Fails if a shared object prints as its type alone, or if the numbering starts over between
/// a tree and the nodes written after it.
#[test]
fn a_shared_object_prints_its_number_in_the_record() {
    let (first, second) = (Arc::new(7_u8), Arc::new(7_u8));
    let tree = Tree(vec![
        (Grouped(Arc::clone(&first)), vec![1]),
        (Grouped(Arc::clone(&second)), vec![]),
    ]);
    let alone = [Grouped(Arc::clone(&second)), Grouped(Arc::new(7))];
    let mut record = Record::new();
    record.tree(0, &tree, NodeDetails::kind().fields(Names::All));
    record.node(0, &alone[0], NodeDetails::kind().fields(Names::All));
    record.node(0, &alone[1], NodeDetails::kind().fields(Names::All));
    assert_eq!(
        record.finish(),
        concat!(
            "Grouped  group=Group#1\n",
            "  Grouped  group=Group#2\n",
            "Grouped  group=Group#2\n",
            "Grouped  group=Group#3\n",
        )
    );
}

fn raises(out: &mut Fields<'_>) {
    out.field("before", &1_u32);
    panic!("the description gave up");
}

/// An object whose description panics keeps its line, with the fields it wrote before and the
/// failure, in a tree and alone, and the nodes after it are written: one object's defect does
/// not cost the record of the frame. The failure is printed in every record, with its message
/// only in a record that keeps the object's fields, since the message may hold one of their
/// values: a record of the tree's facts alone names the failure and no more.
///
/// Fails if the panic leaves the record, if a record that keeps no field hides it, or if one
/// that keeps no field prints its message.
#[test]
fn a_description_that_panics_keeps_its_line() {
    let tree = Tree(vec![
        (Node::new("Row", nothing), vec![1, 2]),
        (Node::new("Bad", raises), vec![]),
        (Node::new("Leaf", extent), vec![]),
    ]);
    let alone = Node::new("Bad", raises);
    let mut record = Record::new();
    record.tree(0, &tree, NodeDetails::kind());
    record.tree(0, &tree, NodeDetails::kind().facts(Names::Only(&["owed"])));
    record.node(0, &alone, NodeDetails::kind().fields(Names::All));
    assert_eq!(
        record.finish(),
        concat!(
            "Row\n",
            "  Bad  inspect_failed\n",
            "  Leaf\n",
            "Row  owed=true\n",
            "  Bad  owed=true  inspect_failed\n",
            "  Leaf  owed=true\n",
            "Bad  before=1  inspect_failed=\"the description gave up\"\n",
        )
    );
}

/// The tree whose facts panic over the node in `slot`, after writing one.
struct Reticent {
    tree: Tree,
    slot: u32,
}

impl InspectTree for Reticent {
    type Node = Node;

    fn root(&self) -> Option<InspectId> {
        self.tree.root()
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, Node>> {
        self.tree.node(id)
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        self.tree.children(id)
    }

    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        self.tree.facts(id, out);
        assert!(
            id != InspectId::from(render(self.slot)),
            "the tree lost the node"
        );
    }
}

/// A panic of what a tree says of a node prints its message in a record that keeps the node's
/// facts, and a panic of the node's own description in one that keeps its fields. A record
/// that keeps neither part names the failure once, and one that prints a message prints no
/// bare name beside it.
///
/// Fails if a record prints a message of a part it does not keep, or names one failure twice.
#[test]
fn a_tree_that_panics_over_a_node_prints_its_message_with_the_facts() {
    let tree = Reticent {
        tree: Tree(vec![
            (Node::new("Row", nothing), vec![1]),
            (Node::new("Bad", raises), vec![]),
        ]),
        slot: 1,
    };
    let mut record = Record::new();
    record.tree(
        0,
        &tree,
        NodeDetails::kind().facts(Names::Only(&["owed", INSPECT_FAILED])),
    );
    record.tree(0, &tree, NodeDetails::kind().fields(Names::All));
    record.tree(0, &tree, NodeDetails::kind());
    assert_eq!(
        record.finish(),
        concat!(
            "Row  owed=true\n",
            "  Bad  owed=true  inspect_failed=\"the tree lost the node\"\n",
            "Row\n",
            "  Bad  before=1  inspect_failed=\"the description gave up\"\n",
            "Row\n",
            "  Bad  inspect_failed\n",
        )
    );
}

/// The object that writes, among its fields, one under the name a failure is recorded with.
struct Pretender;

impl Inspect for Pretender {
    fn kind(&self) -> &'static str {
        "Pretender"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("width", &1.0);
        out.field(INSPECT_FAILED, "not a failure");
    }
}

/// [`INSPECT_FAILED`] is reserved for a description that failed: a field an object writes under
/// that name is not recorded, so a record that prints the name prints a failure.
///
/// Fails if the snapshot records the object's own `inspect_failed` field.
#[test]
fn a_field_written_under_the_failure_s_name_is_not_recorded() {
    let pretender = Pretender;
    let mut record = Record::new();
    record.node(0, &pretender, NodeDetails::kind().fields(Names::All));
    record.node(0, &pretender, NodeDetails::kind());
    assert_eq!(record.finish(), "Pretender  width=1\nPretender\n");
}
