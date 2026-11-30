//! The text of a seam's record (ADR-0406 §1): what a tree, or one object, prints as, so that
//! two frames that are the same print the same text and a program can compare them.
//!
//! One node is one line: two spaces a level, its kind with any type arguments, then each kept
//! field as `name=value`. A value prints as [`Value`](crate::inspect::Value) displays it, which
//! for a number is the shortest text that reads back as the same number, and a line break
//! inside one is escaped. A colour is the exception: it displays as four bytes, and a record
//! prints the channels it holds (`rgba(1, 0.5, 0, 1)`).
//!
//! A record is the [`snapshot`](crate::inspect::snapshot()) of what it was given, printed, so
//! what the snapshot decides holds here too. An object whose description panics, in its
//! [`Inspect::inspect`] or in what its tree says of it, keeps its line, with what was written
//! before and the fact [`INSPECT_FAILED`], and the walk goes on. An object nodes
//! share ([`Value::Shared`](crate::inspect::Value::Shared)) prints as its type and its number
//! among the objects of that type the record met (`group=BackdropGroup#2`).
//!
//! Nothing a process mints is printed, since two runs mint apart. A node has no id: its line is
//! its place in the walk. A field whose value is a [`Value::Link`](crate::inspect::Value::Link)
//! prints its name alone. A field [`Kept::minted`] names prints the order its value first
//! appeared in, in this record (`link=#1`), so two nodes that hold one identity still read as
//! holding one.
//!
//! ```
//! use flui_foundation::inspect::{Fields, Inspect};
//! use flui_foundation::testing::seam::{Kept, Names, Record};
//!
//! struct Gap(f64);
//! impl Inspect for Gap {
//!     fn kind(&self) -> &'static str {
//!         "Gap"
//!     }
//!     fn inspect(&self, out: &mut Fields<'_>) {
//!         out.field("extent", &self.0);
//!     }
//! }
//!
//! let gap = Gap(0.1 + 0.2);
//! let mut record = Record::new();
//! record.line(0, format_args!("row"));
//! record.node(1, &gap, Kept::kind().fields(Names::All));
//! assert_eq!(record.finish(), "row\n  Gap  extent=0.30000000000000004\n");
//! ```

use core::fmt::{self, Write as _};
use core::marker::PhantomData;

use crate::inspect::snapshot::{Numbering, describe, snapshot_numbered};
use crate::inspect::{
    INSPECT_FAILED, Inspect, InspectTree, Level, OwnedField, OwnedValue, SnapshotQuery,
};

/// Which of a node's facts, or of its fields, a record keeps, by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Names<'a> {
    /// Every one.
    All,
    /// None of them.
    None,
    /// The ones named.
    Only(&'a [&'static str]),
    /// Every one but the ones named.
    Except(&'a [&'static str]),
}

impl Names<'_> {
    fn keeps(self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Only(names) => names.contains(&name),
            Self::Except(names) => !names.contains(&name),
        }
    }
}

/// The fields of a node that hold identities of one kind the process minted.
#[derive(Clone, Copy, Debug)]
pub struct Minted<'a> {
    identity: &'static str,
    fields: &'a [&'static str],
}

impl<'a> Minted<'a> {
    /// The fields named `fields`, as identities of the kind `identity` (`"link"`).
    #[must_use]
    pub const fn new(identity: &'static str, fields: &'a [&'static str]) -> Self {
        Self { identity, fields }
    }
}

/// What a record prints of a node after its kind.
#[derive(Clone, Copy, Debug)]
pub struct Kept<'a> {
    facts: Names<'a>,
    fields: Names<'a>,
    minted: &'a [Minted<'a>],
}

impl<'a> Kept<'a> {
    /// The kind alone.
    #[must_use]
    pub const fn kind() -> Self {
        Self {
            facts: Names::None,
            fields: Names::None,
            minted: &[],
        }
    }

    /// With these of what the tree knows of the node ([`InspectTree::facts`]).
    #[must_use]
    pub const fn facts(mut self, facts: Names<'a>) -> Self {
        self.facts = facts;
        self
    }

    /// With these of the fields the object writes of itself ([`Inspect::inspect`]).
    #[must_use]
    pub const fn fields(mut self, fields: Names<'a>) -> Self {
        self.fields = fields;
        self
    }

    /// With the fields each of `minted` names taken as identities the process minted, of the
    /// kind it names them by. An unsigned value prints as `#n`, the order it first appeared in
    /// among the identities of that kind in the record. A sequence prints its items each so,
    /// and an item that is not unsigned as `_`. Any other value prints its name alone.
    ///
    /// Two kinds number apart, so a link and a texture the process happened to give one number
    /// do not read as one.
    #[must_use]
    pub const fn minted(mut self, minted: &'a [Minted<'a>]) -> Self {
        self.minted = minted;
        self
    }
}

/// A record being written.
///
/// Everything written into one record is borrowed for `'a`: a shared object is numbered by its
/// address, so two objects of one record must be alive at once for their numbers to tell them
/// apart. An object that does not outlive the record is refused:
///
/// ```compile_fail,E0597
/// use flui_foundation::inspect::{Fields, Inspect};
/// use flui_foundation::testing::seam::{Kept, Record};
///
/// struct Gap;
/// impl Inspect for Gap {
///     fn kind(&self) -> &'static str {
///         "Gap"
///     }
///     fn inspect(&self, _: &mut Fields<'_>) {}
/// }
///
/// let mut record = Record::new();
/// {
///     let gap = Gap;
///     record.node(0, &gap, Kept::kind());
/// }
/// record.finish();
/// ```
pub struct Record<'a> {
    text: String,
    /// The minted identities met so far, each after its kind: one prints as its place among
    /// those of its kind, from 1.
    minted: Vec<(&'static str, u64)>,
    /// The shared objects met so far, numbered per type as a snapshot numbers them.
    shared: Numbering,
    alive: PhantomData<&'a ()>,
}

impl fmt::Debug for Record<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record")
            .field("text", &self.text)
            .finish_non_exhaustive()
    }
}

impl Default for Record<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> Record<'a> {
    /// An empty record.
    #[must_use]
    pub fn new() -> Self {
        Self {
            text: String::new(),
            minted: Vec::new(),
            shared: Numbering::default(),
            alive: PhantomData,
        }
    }

    /// Writes the [`snapshot`](crate::inspect::snapshot()) of `tree` from its root at `depth`,
    /// a node a line in the snapshot's order
    /// ([`SnapshotNode::iter`](crate::inspect::SnapshotNode::iter)).
    ///
    /// A node the tree names and does not hold, its root included, is left out with what is
    /// under it, as the snapshot leaves it out.
    pub fn tree<T: InspectTree + ?Sized>(&mut self, depth: usize, tree: &'a T, kept: Kept<'_>) {
        let Ok(snapshot) = snapshot_numbered(tree, SnapshotQuery::default(), &mut self.shared)
        else {
            return;
        };
        // The children still to come of each node on the path to the one written last.
        let mut open: Vec<usize> = Vec::new();
        for node in snapshot.iter() {
            self.described(
                depth + open.len(),
                node.kind,
                &node.kind_args,
                [&node.facts, &node.fields],
                kept,
            );
            if let Some(left) = open.last_mut() {
                *left -= 1;
            }
            open.push(node.children.len());
            while open.last() == Some(&0) {
                open.pop();
            }
        }
    }

    /// Writes `object` as one line at `depth`. An object outside a tree has no facts.
    pub fn node<N: Inspect + ?Sized>(&mut self, depth: usize, object: &'a N, kept: Kept<'_>) {
        let described = describe(object, Level::Debug, &mut self.shared, |_| {});
        self.described(
            depth,
            object.kind(),
            &described.kind_args,
            [&described.facts, &described.fields],
            kept,
        );
    }

    fn described(
        &mut self,
        depth: usize,
        kind: &str,
        arguments: &[&'static str],
        [facts, fields]: [&[OwnedField]; 2],
        kept: Kept<'_>,
    ) {
        self.indent(depth);
        self.text.push_str(kind);
        for (index, argument) in arguments.iter().enumerate() {
            self.text.push_str(if index == 0 { "<" } else { ", " });
            self.text.push_str(argument);
        }
        if !arguments.is_empty() {
            self.text.push('>');
        }
        for fact in facts {
            // A description that failed says so in every record of its node, whatever is kept.
            if fact.name == INSPECT_FAILED || kept.facts.keeps(fact.name) {
                self.field(fact, kept.minted);
            }
        }
        for field in fields {
            if kept.fields.keeps(field.name) {
                self.field(field, kept.minted);
            }
        }
        self.text.push('\n');
    }

    /// `field` after the gap that parts two fields.
    fn field(&mut self, field: &OwnedField, minted: &[Minted<'_>]) {
        self.text.push_str("  ");
        self.text.push_str(field.name);
        let minted = minted
            .iter()
            .find(|minted| minted.fields.contains(&field.name))
            .map(|minted| minted.identity);
        let named_alone = match &field.value {
            OwnedValue::Link(_) => true,
            OwnedValue::Uint(_) | OwnedValue::Seq(_) => false,
            _ => minted.is_some(),
        };
        if !named_alone {
            self.text.push('=');
            self.value(&field.value, minted);
        }
    }

    /// `value` as a record prints it; `minted` is the kind of identity its field holds, when it
    /// holds ones the process minted.
    fn value(&mut self, value: &OwnedValue, minted: Option<&'static str>) {
        match value {
            OwnedValue::Seq(items) => {
                self.text.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        self.text.push_str(", ");
                    }
                    self.value(item, minted);
                }
                self.text.push(']');
            }
            OwnedValue::Uint(value) if let Some(identity) = minted => {
                let place = self.place(identity, *value);
                write_one_line(&mut self.text, format_args!("#{place}"));
            }
            // An identity with no place to print: the item is counted, not named.
            OwnedValue::Link(_) => self.text.push('_'),
            _ if minted.is_some() => self.text.push('_'),
            // The text its `Debug` wrote, as it wrote it.
            OwnedValue::Debug(text) => write_one_line(&mut self.text, format_args!("{text}")),
            // A colour displays as its four bytes; the record prints the channels it holds.
            OwnedValue::Color(color) => write_one_line(
                &mut self.text,
                format_args!(
                    "rgba({}, {}, {}, {})",
                    color.red, color.green, color.blue, color.alpha
                ),
            ),
            value => {
                if let Some(value) = value.as_value() {
                    write_one_line(&mut self.text, format_args!("{value}"));
                }
            }
        }
    }

    /// The place `value` first appeared at among the identities of the kind `identity` in the
    /// record, from 1: what a value the process minted prints as, on a line a caller writes
    /// itself as on a node's. Two kinds number apart, so a link and a texture that the process
    /// happened to give one number do not read as one.
    pub fn place(&mut self, identity: &'static str, value: u64) -> usize {
        let mut of_kind = self.minted.iter().filter(|(kind, _)| *kind == identity);
        let met = of_kind.position(|(_, seen)| *seen == value);
        met.unwrap_or_else(|| {
            self.minted.push((identity, value));
            self.minted
                .iter()
                .filter(|(kind, _)| *kind == identity)
                .count()
                - 1
        }) + 1
    }

    /// Writes `text` as one line at `depth`: what a record says that no object describes.
    pub fn line(&mut self, depth: usize, text: fmt::Arguments<'_>) {
        self.indent(depth);
        write_one_line(&mut self.text, text);
        self.text.push('\n');
    }

    fn indent(&mut self, depth: usize) {
        self.text.extend(core::iter::repeat_n("  ", depth));
    }

    /// The record's text: every line ends with a line feed.
    #[must_use]
    pub fn finish(self) -> String {
        self.text
    }
}

/// Appends `text` to `out` with every line break in it escaped, so a value never starts a line.
fn write_one_line(out: &mut String, text: fmt::Arguments<'_>) {
    struct OneLine<'a>(&'a mut String);

    impl fmt::Write for OneLine<'_> {
        fn write_str(&mut self, piece: &str) -> fmt::Result {
            let mut rest = piece;
            while let Some(at) = rest.find(['\n', '\r']) {
                self.0.push_str(&rest[..at]);
                self.0.push_str(if rest.as_bytes()[at] == b'\n' {
                    "\\n"
                } else {
                    "\\r"
                });
                rest = &rest[at + 1..];
            }
            self.0.push_str(rest);
            Ok(())
        }
    }

    // A `String` takes every write, so an error here is one a `Display` returned of its own:
    // what it wrote before that stays in the line.
    let _ = OneLine(out).write_fmt(text);
}
