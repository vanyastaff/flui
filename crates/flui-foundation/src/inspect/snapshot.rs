//! The owned snapshot of a tree walk, and typed access to it.

use core::fmt;
use core::num::NonZeroU32;
use core::time::Duration;
use rustc_hash::FxHashMap;

use crate::geometry::{EdgeInsets, Matrix4, Offset, Rect, Size};

use super::fields::{Field, Fields, Inspect, Level, Meta, Seq, Sink, Unit};
use super::tree::{InspectId, InspectTree, Link, Links};
use super::value::{Identity, Rgba, SharedObject, Value};

/// A [`Value`] that owns its data, as a snapshot keeps it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum OwnedValue {
    /// A flag.
    Bool(bool),
    /// A signed integer.
    Int(i64),
    /// An unsigned integer.
    Uint(u64),
    /// A float.
    Float(f64),
    /// Text.
    Str(String),
    /// A fieldless enum variant.
    Variant {
        /// The enum's name.
        ty: &'static str,
        /// The variant's name.
        name: &'static str,
    },
    /// A logical size.
    Size(Size),
    /// A logical offset.
    Offset(Offset),
    /// A logical rectangle.
    Rect(Rect),
    /// A colour.
    Color(Rgba),
    /// Insets on the four edges.
    EdgeInsets(EdgeInsets),
    /// A transform.
    Matrix(Box<Matrix4>),
    /// A span of time.
    Duration(Duration),
    /// A typed reference to a node of another tree.
    Link(Link),
    /// An object nodes may share, by its number in the snapshot.
    Shared {
        /// The type the object is named by.
        ty: &'static str,
        /// Its number among the objects of its type.
        number: NonZeroU32,
    },
    /// A type that only has `Debug`, as its `Debug` text.
    Debug(String),
    /// No value.
    None,
    /// A sequence field's items.
    Seq(Vec<OwnedValue>),
}

impl OwnedValue {
    /// An owned copy of `value` alone: shared objects in it are numbered within it.
    #[must_use]
    pub fn from_value(value: Value<'_>) -> Self {
        Self::numbered(value, &mut Numbering::default())
    }

    fn numbered(value: Value<'_>, numbering: &mut Numbering) -> Self {
        match value {
            Value::Bool(value) => Self::Bool(value),
            Value::Int(value) => Self::Int(value),
            Value::Uint(value) => Self::Uint(value),
            Value::Float(value) => Self::Float(value),
            Value::Str(text) => Self::Str(text.to_owned()),
            Value::Variant { ty, name } => Self::Variant { ty, name },
            Value::Size(size) => Self::Size(size),
            Value::Offset(offset) => Self::Offset(offset),
            Value::Rect(rect) => Self::Rect(rect),
            Value::Color(color) => Self::Color(color),
            Value::EdgeInsets(insets) => Self::EdgeInsets(insets),
            Value::Matrix(matrix) => Self::Matrix(Box::new(*matrix)),
            Value::Duration(duration) => Self::Duration(duration),
            Value::Link(link) => Self::Link(link),
            Value::Shared(shared) => Self::Shared {
                ty: shared.ty(),
                number: numbering.number(shared),
            },
            Value::Debug(value) => Self::Debug(format!("{value:?}")),
            Value::None => Self::None,
        }
    }

    /// The value, borrowed. A sequence has no single value and answers `None`.
    #[must_use]
    pub fn as_value(&self) -> Option<Value<'_>> {
        Some(match self {
            Self::Bool(value) => Value::Bool(*value),
            Self::Int(value) => Value::Int(*value),
            Self::Uint(value) => Value::Uint(*value),
            Self::Float(value) => Value::Float(*value),
            Self::Str(text) => Value::Str(text),
            Self::Variant { ty, name } => Value::Variant { ty, name },
            Self::Size(size) => Value::Size(*size),
            Self::Offset(offset) => Value::Offset(*offset),
            Self::Rect(rect) => Value::Rect(*rect),
            Self::Color(color) => Value::Color(*color),
            Self::EdgeInsets(insets) => Value::EdgeInsets(*insets),
            Self::Matrix(matrix) => Value::Matrix(matrix),
            Self::Duration(duration) => Value::Duration(*duration),
            Self::Link(link) => Value::Link(*link),
            Self::Shared { ty, number } => Value::Shared(SharedObject::numbered(ty, *number)),
            // The text, so it prints as written rather than quoted.
            Self::Debug(text) => Value::Debug(super::value::DebugField(text)),
            Self::None => Value::None,
            Self::Seq(_) => return None,
        })
    }

    /// The variant's name, as a field error names what it found.
    #[must_use]
    pub fn kind_name(&self) -> &'static str {
        self.as_value().map_or("seq", |value| value.kind_name())
    }
}

/// Prints as [`Value`] does; a sequence prints its items in brackets.
impl fmt::Display for OwnedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Self::Seq(items) = self {
            f.write_str("[")?;
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{item}")?;
            }
            return f.write_str("]");
        }
        match self.as_value() {
            Some(Value::Debug(_)) => match self {
                Self::Debug(text) => f.write_str(text),
                _ => unreachable!("BUG: only an owned Debug value borrows as Value::Debug"),
            },
            Some(value) => write!(f, "{value}"),
            None => Ok(()),
        }
    }
}

/// One field of a snapshot node.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnedField {
    /// The field's name.
    pub name: &'static str,
    /// Its value.
    pub value: OwnedValue,
    /// How much detail it is.
    pub level: Level,
    /// What it measures.
    pub unit: Option<Unit>,
    /// Its default, when it has one.
    pub default: Option<OwnedValue>,
}

impl OwnedField {
    /// Whether the value equals the field's default.
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.default.as_ref().is_some_and(|default| {
            match (default.as_value(), self.value.as_value()) {
                (Some(default), Some(value)) => default == value,
                _ => false,
            }
        })
    }
}

/// How much of a tree a snapshot takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotQuery {
    /// Where to start; `None` for the tree's root.
    pub root: Option<InspectId>,
    /// How many levels below the start to descend; `None` for all.
    pub max_depth: Option<u32>,
    /// How many nodes to take at most, the start node among them, so a snapshot always has one;
    /// the rest are counted in `omitted_children`.
    pub max_nodes: Option<NonZeroU32>,
    /// The most detailed fields to keep.
    pub level: Level,
}

impl Default for SnapshotQuery {
    fn default() -> Self {
        Self {
            root: None,
            max_depth: None,
            max_nodes: None,
            level: Level::Debug,
        }
    }
}

/// One node of an owned snapshot.
pub struct SnapshotNode {
    /// The node's id in its tree.
    pub id: InspectId,
    /// Its kind.
    pub kind: &'static str,
    /// Its kind's type arguments, for a generic kind.
    pub kind_args: Vec<&'static str>,
    /// What the tree knows about the node ([`InspectTree::facts`]), in the order written:
    /// [`fact_as`](Self::fact_as) reads these.
    ///
    /// They are kept apart from [`fields`](Self::fields), so a fact and an object's field of
    /// the same name never stand for each other.
    pub facts: Vec<OwnedField>,
    /// The object's own fields ([`Inspect::inspect`]), in the order written:
    /// [`get`](Self::get) reads these.
    pub fields: Vec<OwnedField>,
    /// Its committed bounds in its parent's logical coordinates.
    pub rect: Option<Rect>,
    /// Its counterparts in the other trees.
    pub links: Links,
    /// Its children that were taken.
    pub children: Vec<SnapshotNode>,
    /// Its children left out by the depth or node limit.
    pub omitted_children: u32,
    /// How many of its facts and fields are [`Value::Debug`] (untyped).
    pub debug_fields: u32,
}

/// Why a snapshot could not be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SnapshotError {
    /// The tree has no root.
    #[error("the tree is empty")]
    Empty,
    /// The start node is not in the tree: it was removed, or its slot holds a newer node.
    #[error("{0} is gone")]
    Gone(InspectId),
    /// The tree's owner is in the middle of something further up this thread's stack (named
    /// here, such as `building`), so the snapshot was asked for from inside it: from a `build`,
    /// an `inspect` or a callback. Ask again once that has returned.
    #[error("the tree is busy {0}")]
    Busy(&'static str),
}

/// What a snapshot records on a node whose description panicked: a fact when what the tree says
/// of it ([`InspectTree::facts`]) panicked, a field when its [`Inspect::inspect`] did, each the
/// panic's message, or `"opaque panic"` for a payload without one. What was written before the
/// panic is kept, and the walk goes on to the next node.
///
/// The name is reserved: a field a description writes under it is not recorded, so a snapshot
/// that holds it holds a failure.
pub const INSPECT_FAILED: &str = "inspect_failed";

/// Takes an owned snapshot of `tree` from the query's start node.
///
/// The walk keeps its own stack, so a deep chain costs no Rust stack; so do the snapshot's own
/// walks ([`iter`](SnapshotNode::iter), [`diff`](super::diff()), [`render`](super::render())) and
/// its clone, comparison, `Debug` and drop.
///
/// # Errors
///
/// [`SnapshotError::Empty`] for a tree with no root and no start node asked for, and
/// [`SnapshotError::Gone`] when the start node asked for is not in the tree.
pub fn snapshot<T: InspectTree + ?Sized>(
    tree: &T,
    query: SnapshotQuery,
) -> Result<SnapshotNode, SnapshotError> {
    // One numbering for the whole walk: every node borrowed below stays alive until it ends,
    // so no two objects numbered here can share an address.
    snapshot_numbered(tree, query, &mut Numbering::default())
}

/// [`snapshot`] with its shared objects numbered by `numbering`, so that several walks, and
/// objects described outside one ([`describe`]), number as one.
///
/// Every object a walk numbers has to stay alive for as long as `numbering` is used: an address
/// freed and taken again would give two objects one number.
pub(crate) fn snapshot_numbered<T: InspectTree + ?Sized>(
    tree: &T,
    query: SnapshotQuery,
    numbering: &mut Numbering,
) -> Result<SnapshotNode, SnapshotError> {
    let start = query
        .root
        .or_else(|| tree.root())
        .ok_or(SnapshotError::Empty)?;
    let mut budget = query.max_nodes.map_or(u32::MAX, NonZeroU32::get);
    let mut node =
        take(tree, start, &query, &mut budget, numbering).ok_or(SnapshotError::Gone(start))?;
    let mut children = tree.children(start);
    let mut depth = 0_u32;
    // The ancestors of `node` being filled, each with its children still to visit.
    let mut open = Vec::new();
    loop {
        if let Some(child) = children.next() {
            let descend = query.max_depth.is_none_or(|max| depth < max);
            if descend
                && budget > 0
                && let Some(taken) = take(tree, child, &query, &mut budget, numbering)
            {
                open.push((node, children, depth));
                (node, children, depth) = (taken, tree.children(child), depth + 1);
            } else {
                node.omitted_children = node.omitted_children.saturating_add(1);
            }
            continue;
        }
        let Some((mut parent, rest, parent_depth)) = open.pop() else {
            return Ok(node);
        };
        parent.children.push(node);
        (node, children, depth) = (parent, rest, parent_depth);
    }
}

/// The node `id` without its children, or `None` when the tree has no such node.
fn take<T: InspectTree + ?Sized>(
    tree: &T,
    id: InspectId,
    query: &SnapshotQuery,
    budget: &mut u32,
    numbering: &mut Numbering,
) -> Option<SnapshotNode> {
    let view = tree.node(id)?;
    *budget = budget.saturating_sub(1);
    let object_description = describe(view.object, query.level, numbering, |out| {
        tree.facts(id, out);
    });
    Some(SnapshotNode {
        id,
        kind: view.object.kind(),
        kind_args: object_description.kind_args,
        facts: object_description.facts,
        fields: object_description.fields,
        rect: view.rect,
        links: view.links,
        children: Vec::new(),
        omitted_children: 0,
        debug_fields: object_description.debug_fields,
    })
}

/// What an object says of itself, owned: the part of a [`SnapshotNode`] that needs no tree.
pub(crate) struct ObjectDescription {
    /// Its kind's type arguments.
    pub(crate) kind_args: Vec<&'static str>,
    /// What `facts` wrote, up to its panic when it raised one, and then [`INSPECT_FAILED`] with
    /// the panic's message.
    pub(crate) facts: Vec<OwnedField>,
    /// What the object's `inspect` wrote, up to its panic when it raised one, and then
    /// [`INSPECT_FAILED`] with the panic's message.
    pub(crate) fields: Vec<OwnedField>,
    /// How many of the two are [`Value::Debug`].
    pub(crate) debug_fields: u32,
}

/// Describes `object` with the fields at or under `level`, after the facts `facts` writes of
/// it. A panic of `facts` is recorded as the [`INSPECT_FAILED`] fact and a panic of its
/// [`Inspect::inspect`] as the [`INSPECT_FAILED`] field, and what each wrote before it is kept.
/// The two are contained apart, so a description the tree could not finish still leaves the
/// object's own, and a failure is read with the part it cut short.
pub(crate) fn describe<N: Inspect + ?Sized>(
    object: &N,
    level: Level,
    numbering: &mut Numbering,
    facts: impl FnOnce(&mut Fields<'_>),
) -> ObjectDescription {
    let mut kind_args = Vec::new();
    object.kind_args(&mut |arg| kind_args.push(arg));
    let mut sink = OwnedSink {
        level,
        fields: Vec::new(),
        debug_fields: 0,
        numbering,
    };
    // Both run user code: a fact that holds a `Debug` value formats it (a view's key), a render
    // object writes what its layout computed through the tree, and an object's `inspect` is its
    // author's. A panic of either is this node's, not the snapshot's, and is recorded in the
    // part it cut short.
    let mut facts_failure = crate::panic::FirstPanic::new();
    facts_failure.contain(|| facts(&mut Fields::new(&mut sink)));
    let written = sink.fields.len();
    let mut fields_failure = crate::panic::FirstPanic::new();
    fields_failure.contain(|| object.inspect(&mut Fields::new(&mut sink)));
    let mut facts = sink.fields;
    let mut fields = facts.split_off(written);
    record_failure(&facts_failure, &mut facts);
    record_failure(&fields_failure, &mut fields);
    // Dropping the collectors discards the payloads under containment.
    drop((facts_failure, fields_failure));
    ObjectDescription {
        kind_args,
        facts,
        fields,
        debug_fields: sink.debug_fields,
    }
}

/// Appends [`INSPECT_FAILED`] to `part` when `failure` holds the panic that cut it short.
fn record_failure(failure: &crate::panic::FirstPanic, part: &mut Vec<OwnedField>) {
    if let Some(payload) = failure.held() {
        let message = crate::panic::payload_text(payload).unwrap_or("opaque panic");
        part.push(OwnedField {
            name: INSPECT_FAILED,
            value: OwnedValue::Str(message.to_owned()),
            level: Level::Summary,
            unit: None,
            default: None,
        });
    }
}

/// Numbers shared objects per type, in the order a walk meets them.
#[derive(Default)]
pub(crate) struct Numbering {
    numbers: FxHashMap<(&'static str, Identity), NonZeroU32>,
    last: FxHashMap<&'static str, NonZeroU32>,
}

impl Numbering {
    pub(crate) fn number(&mut self, shared: SharedObject<'_>) -> NonZeroU32 {
        let Some(identity) = shared.identity() else {
            return shared
                .number()
                .expect("BUG: a shared value is either live or numbered");
        };
        *self
            .numbers
            .entry((shared.ty(), identity))
            .or_insert_with(|| {
                let next = self.last.get(shared.ty()).map_or(NonZeroU32::MIN, |last| {
                    last.checked_add(1)
                        .expect("BUG: a walk takes at most u32::MAX nodes")
                });
                self.last.insert(shared.ty(), next);
                next
            })
    }
}

/// Copies fields at or under its level.
struct OwnedSink<'n> {
    level: Level,
    fields: Vec<OwnedField>,
    debug_fields: u32,
    numbering: &'n mut Numbering,
}

impl OwnedSink<'_> {
    fn push(&mut self, name: &'static str, value: OwnedValue, meta: Meta<'_>) {
        // The name a failure is recorded under means a failure: a field written under it is not.
        if name == INSPECT_FAILED {
            return;
        }
        if matches!(value, OwnedValue::Debug(_)) {
            self.debug_fields = self.debug_fields.saturating_add(1);
        }
        self.fields.push(OwnedField {
            name,
            value,
            level: meta.level,
            unit: meta.unit,
            default: meta
                .default
                .map(|value| OwnedValue::numbered(value, self.numbering)),
        });
    }
}

impl Sink for OwnedSink<'_> {
    fn field(&mut self, field: Field<'_>) {
        if field.meta.level <= self.level {
            let value = OwnedValue::numbered(field.value, self.numbering);
            self.push(field.name, value, field.meta);
        }
    }

    fn seq(&mut self, name: &'static str, meta: Meta<'_>, items: &dyn Seq) {
        if meta.level <= self.level {
            let mut values = Vec::new();
            items.each(&mut |item| values.push(OwnedValue::numbered(item, self.numbering)));
            self.push(name, OwnedValue::Seq(values), meta);
        }
    }
}

/// Why a typed field read failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FieldError {
    /// The node has no such field.
    #[error("{kind} {id} has no field `{name}`")]
    Missing {
        /// The node's kind.
        kind: &'static str,
        /// The node's id.
        id: InspectId,
        /// The field asked for.
        name: String,
    },
    /// The field holds another kind of value.
    #[error("{kind} {id}'s field `{name}` is {found}, not {expected}")]
    WrongKind {
        /// The node's kind.
        kind: &'static str,
        /// The node's id.
        id: InspectId,
        /// The field asked for.
        name: String,
        /// The kind of value asked for.
        expected: &'static str,
        /// The kind of value the field holds.
        found: &'static str,
    },
}

/// A type a snapshot field can be read as.
pub trait FromField<'a>: Sized {
    /// The value kind this type reads, as an error names it.
    const EXPECTED: &'static str;

    /// The field's value as `Self`, or `None` when it holds another kind.
    fn from_field(value: &'a OwnedValue) -> Option<Self>;
}

macro_rules! from_field {
    ($($ty:ty => $expected:literal, $pattern:pat => $out:expr;)*) => {$(
        impl<'a> FromField<'a> for $ty {
            const EXPECTED: &'static str = $expected;

            fn from_field(value: &'a OwnedValue) -> Option<Self> {
                match value {
                    $pattern => Some($out),
                    _ => None,
                }
            }
        }
    )*};
}

from_field! {
    bool => "bool", OwnedValue::Bool(value) => *value;
    i64 => "int", OwnedValue::Int(value) => *value;
    u64 => "uint", OwnedValue::Uint(value) => *value;
    f64 => "float", OwnedValue::Float(value) => *value;
    &'a str => "str", OwnedValue::Str(text) => text.as_str();
    Size => "size", OwnedValue::Size(size) => *size;
    Offset => "offset", OwnedValue::Offset(offset) => *offset;
    Rect => "rect", OwnedValue::Rect(rect) => *rect;
    Rgba => "color", OwnedValue::Color(color) => *color;
    EdgeInsets => "edge_insets", OwnedValue::EdgeInsets(insets) => *insets;
    &'a Matrix4 => "matrix", OwnedValue::Matrix(matrix) => matrix.as_ref();
    Duration => "duration", OwnedValue::Duration(duration) => *duration;
    Link => "link", OwnedValue::Link(link) => *link;
    SharedObject<'a> => "shared", OwnedValue::Shared { ty, number } => SharedObject::numbered(ty, *number);
    &'a [OwnedValue] => "seq", OwnedValue::Seq(items) => items.as_slice();
}

/// A variant field read by its variant name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Variant<'a> {
    /// The enum's name.
    pub ty: &'a str,
    /// The variant's name.
    pub name: &'a str,
}

impl<'a> FromField<'a> for Variant<'a> {
    const EXPECTED: &'static str = "variant";

    fn from_field(value: &'a OwnedValue) -> Option<Self> {
        match value {
            OwnedValue::Variant { ty, name } => Some(Self { ty, name }),
            _ => None,
        }
    }
}

/// Why a lookup by kind did not find exactly one node.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MatchError {
    /// No node matched.
    #[error("no {kind} in the tree")]
    None {
        /// The kind looked for.
        kind: String,
    },
    /// Several nodes matched.
    #[error("{count} nodes are {kind}: {ids:?}; name one by its id or link")]
    Ambiguous {
        /// The kind looked for.
        kind: String,
        /// How many matched.
        count: usize,
        /// The ids of the matches.
        ids: Vec<InspectId>,
    },
}

/// The nodes of one kind, in tree order.
#[derive(Clone, Debug)]
pub struct Matches<'a> {
    kind: String,
    nodes: Vec<&'a SnapshotNode>,
}

impl<'a> Matches<'a> {
    /// The one match.
    ///
    /// # Errors
    ///
    /// [`MatchError::None`] when nothing matched, [`MatchError::Ambiguous`] with the ids when
    /// several did.
    pub fn unique(self) -> Result<&'a SnapshotNode, MatchError> {
        match self.nodes.as_slice() {
            [node] => Ok(node),
            [] => Err(MatchError::None { kind: self.kind }),
            nodes => Err(MatchError::Ambiguous {
                count: nodes.len(),
                ids: nodes.iter().map(|node| node.id).collect(),
                kind: self.kind,
            }),
        }
    }

    /// The matches, in tree order.
    #[must_use]
    pub fn as_slice(&self) -> &[&'a SnapshotNode] {
        &self.nodes
    }

    /// How many nodes matched.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether nothing matched.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

impl<'a> IntoIterator for Matches<'a> {
    type Item = &'a SnapshotNode;
    type IntoIter = std::vec::IntoIter<&'a SnapshotNode>;

    fn into_iter(self) -> Self::IntoIter {
        self.nodes.into_iter()
    }
}

impl SnapshotNode {
    /// The object's own field `name`, untyped.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&OwnedField> {
        self.fields.iter().find(|field| field.name == name)
    }

    /// The object's own field `name` read as `T`: `node.get::<f64>("flex")`. A fact of the
    /// same name is not read; [`fact_as`](Self::fact_as) reads that.
    ///
    /// # Errors
    ///
    /// [`FieldError::Missing`] when the object has no such field, [`FieldError::WrongKind`]
    /// when it holds another kind of value.
    pub fn get<'a, T: FromField<'a>>(&'a self, name: &str) -> Result<T, FieldError> {
        self.read(self.field(name), name)
    }

    /// The tree's fact `name`, untyped.
    #[must_use]
    pub fn fact(&self, name: &str) -> Option<&OwnedField> {
        self.facts.iter().find(|fact| fact.name == name)
    }

    /// The tree's fact `name` read as `T`: `node.fact_as::<bool>("dirty")`. An object's field
    /// of the same name is not read; [`get`](Self::get) reads that.
    ///
    /// # Errors
    ///
    /// [`FieldError::Missing`] when the tree wrote no such fact, [`FieldError::WrongKind`] when
    /// it holds another kind of value.
    pub fn fact_as<'a, T: FromField<'a>>(&'a self, name: &str) -> Result<T, FieldError> {
        self.read(self.fact(name), name)
    }

    fn read<'a, T: FromField<'a>>(
        &self,
        field: Option<&'a OwnedField>,
        name: &str,
    ) -> Result<T, FieldError> {
        let field = field.ok_or_else(|| FieldError::Missing {
            kind: self.kind,
            id: self.id,
            name: name.to_owned(),
        })?;
        T::from_field(&field.value).ok_or_else(|| FieldError::WrongKind {
            kind: self.kind,
            id: self.id,
            name: name.to_owned(),
            expected: T::EXPECTED,
            found: field.value.kind_name(),
        })
    }

    /// This node and its descendants, depth first, parents before children.
    pub fn iter(&self) -> impl Iterator<Item = &SnapshotNode> {
        let mut stack = vec![self];
        core::iter::from_fn(move || {
            let node = stack.pop()?;
            stack.extend(node.children.iter().rev());
            Some(node)
        })
    }

    /// The node whose id is `link`, or that links to it.
    #[must_use]
    pub fn find_by_link(&self, link: Link) -> Option<&SnapshotNode> {
        let mut linked = None;
        for node in self.iter() {
            if node.id.link() == link {
                return Some(node);
            }
            if linked.is_none() && node.links.contains(link) {
                linked = Some(node);
            }
        }
        linked
    }

    /// The nodes of `kind`, in tree order.
    #[must_use]
    pub fn find_by_kind(&self, kind: &str) -> Matches<'_> {
        Matches {
            kind: kind.to_owned(),
            nodes: self.iter().filter(|node| node.kind == kind).collect(),
        }
    }

    /// How many fields of the whole subtree are [`Value::Debug`].
    #[must_use]
    pub fn total_debug_fields(&self) -> u64 {
        self.iter().map(|node| u64::from(node.debug_fields)).sum()
    }
}

impl SnapshotNode {
    /// This node with no children, as a deep walk copies it one level at a time.
    fn shallow(&self) -> Self {
        Self {
            id: self.id,
            kind: self.kind,
            kind_args: self.kind_args.clone(),
            facts: self.facts.clone(),
            fields: self.fields.clone(),
            rect: self.rect,
            links: self.links,
            children: Vec::new(),
            omitted_children: self.omitted_children,
            debug_fields: self.debug_fields,
        }
    }

    /// Whether the two nodes are equal apart from their children.
    fn shallow_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.kind == other.kind
            && self.kind_args == other.kind_args
            && self.facts == other.facts
            && self.fields == other.fields
            && self.rect == other.rect
            && self.links == other.links
            && self.children.len() == other.children.len()
            && self.omitted_children == other.omitted_children
            && self.debug_fields == other.debug_fields
    }
}

/// Copies one level at a time with its own stack, so a deep snapshot costs no Rust stack.
impl Clone for SnapshotNode {
    fn clone(&self) -> Self {
        let (mut node, mut children) = (self.shallow(), self.children.iter());
        // The ancestors of `node` being filled, each with its children still to copy.
        let mut open = Vec::new();
        loop {
            if let Some(child) = children.next() {
                open.push((node, children));
                (node, children) = (child.shallow(), child.children.iter());
                continue;
            }
            let Some((mut parent, rest)) = open.pop() else {
                return node;
            };
            parent.children.push(node);
            (node, children) = (parent, rest);
        }
    }
}

/// Compares one level at a time with its own stack, so a deep snapshot costs no Rust stack.
impl PartialEq for SnapshotNode {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        while let Some((a, b)) = pending.pop() {
            if !a.shallow_eq(b) {
                return false;
            }
            pending.extend(a.children.iter().zip(&b.children));
        }
        true
    }
}

/// Frees the children with its own stack, so a deep snapshot costs no Rust stack.
impl Drop for SnapshotNode {
    fn drop(&mut self) {
        let mut pending = core::mem::take(&mut self.children);
        while let Some(mut node) = pending.pop() {
            pending.append(&mut node.children);
        }
    }
}

/// Lists the subtree in tree order, each node with its depth, its own data and how many
/// children it has, so a deep snapshot costs no Rust stack.
impl fmt::Debug for SnapshotNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut stack = vec![(self, 0_usize)];
        let nodes = core::iter::from_fn(move || {
            let (node, depth) = stack.pop()?;
            stack.extend(node.children.iter().rev().map(|child| (child, depth + 1)));
            Some(Shallow { node, depth })
        });
        f.debug_list().entries(nodes).finish()
    }
}

/// One node of a snapshot's `Debug` list, without its children.
struct Shallow<'a> {
    node: &'a SnapshotNode,
    depth: usize,
}

impl fmt::Debug for Shallow<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let node = self.node;
        f.debug_struct("SnapshotNode")
            .field("depth", &self.depth)
            .field("id", &node.id)
            .field("kind", &node.kind)
            .field("kind_args", &node.kind_args)
            .field("facts", &node.facts)
            .field("fields", &node.fields)
            .field("rect", &node.rect)
            .field("links", &node.links)
            .field("children", &node.children.len())
            .field("omitted_children", &node.omitted_children)
            .field("debug_fields", &node.debug_fields)
            .finish()
    }
}
