//! The text of a seam's record (ADR-0406 §1): what a tree, or one object, prints as, so that
//! two frames that are the same print the same text and a program can compare them.
//!
//! One node is one line: two spaces a level, its kind with any type arguments, then each kept
//! field as `name=value`. A value prints as [`Value`] displays it, which for a number is the
//! shortest text that reads back as the same number, and a line break inside one is escaped.
//!
//! Nothing a process mints is printed, since two runs mint apart. A node has no id: its line is
//! its place in the walk. A field whose value is a [`Value::Link`] prints its name alone. A
//! field [`Kept::minted`] names prints the order its value first appeared in, in this record
//! (`link=#1`), so two nodes that hold one identity still read as holding one.
//!
//! ```
//! use flui_foundation::inspect::{Fields, Inspect};
//! use flui_foundation::testing::record::{Kept, Names, Record};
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
//! let mut record = Record::new();
//! record.line(0, format_args!("row"));
//! record.node(1, &Gap(0.1 + 0.2), Kept::kind().fields(Names::All));
//! assert_eq!(record.finish(), "row\n  Gap  extent=0.30000000000000004\n");
//! ```

use core::fmt::{self, Write as _};

use crate::inspect::{Field, Fields, Inspect, InspectId, InspectTree, Meta, Seq, Sink, Value};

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

/// What a record prints of a node after its kind.
#[derive(Clone, Copy, Debug)]
pub struct Kept<'a> {
    facts: Names<'a>,
    fields: Names<'a>,
    minted: &'a [&'static str],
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

    /// With the fields of these names taken as identities the process minted: an unsigned value
    /// prints as the order it first appeared in, in the record, and any other prints its name
    /// alone.
    #[must_use]
    pub const fn minted(mut self, minted: &'a [&'static str]) -> Self {
        self.minted = minted;
        self
    }
}

/// A record being written.
#[derive(Debug, Default)]
pub struct Record {
    text: String,
    /// The minted identities met so far: one prints as its place here, from 1.
    minted: Vec<u64>,
}

impl Record {
    /// An empty record.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `tree` from its root at `depth`, a node a line in tree order, and returns the
    /// nodes in the order of their lines, so that another record names one by its place.
    ///
    /// A child the tree names and does not hold is left out with what is under it.
    pub fn tree<T: InspectTree + ?Sized>(
        &mut self,
        depth: usize,
        tree: &T,
        kept: Kept<'_>,
    ) -> Vec<InspectId> {
        let mut written = Vec::new();
        let Some(root) = tree.root() else {
            return written;
        };
        // The children still to visit of each node on the path to the one written last.
        let mut open = Vec::new();
        if self.tree_node(depth, tree, root, kept) {
            written.push(root);
            open.push(tree.children(root));
        }
        while let Some(children) = open.last_mut() {
            let Some(child) = children.next() else {
                open.pop();
                continue;
            };
            if self.tree_node(depth + open.len(), tree, child, kept) {
                written.push(child);
                open.push(tree.children(child));
            }
        }
        written
    }

    /// The line of the node `id` of `tree`; `false` when the tree does not hold it.
    fn tree_node<T: InspectTree + ?Sized>(
        &mut self,
        depth: usize,
        tree: &T,
        id: InspectId,
        kept: Kept<'_>,
    ) -> bool {
        let Some(view) = tree.node(id) else {
            return false;
        };
        self.described(depth, view.object, kept, |fields| tree.facts(id, fields));
        true
    }

    /// Writes `object` as one line at `depth`. An object outside a tree has no facts.
    pub fn node<N: Inspect + ?Sized>(&mut self, depth: usize, object: &N, kept: Kept<'_>) {
        self.described(depth, object, kept.facts(Names::None), |_| {});
    }

    fn described<N: Inspect + ?Sized>(
        &mut self,
        depth: usize,
        object: &N,
        kept: Kept<'_>,
        facts: impl FnOnce(&mut Fields<'_>),
    ) {
        self.indent(depth);
        self.text.push_str(object.kind());
        let mut arguments = 0_usize;
        object.kind_args(&mut |argument| {
            self.text.push_str(if arguments == 0 { "<" } else { ", " });
            self.text.push_str(argument);
            arguments += 1;
        });
        if arguments > 0 {
            self.text.push('>');
        }
        let mut line = Line {
            text: &mut self.text,
            seen: &mut self.minted,
            names: kept.facts,
            minted: kept.minted,
        };
        if kept.facts != Names::None {
            facts(&mut Fields::new(&mut line));
        }
        if kept.fields != Names::None {
            line.names = kept.fields;
            object.inspect(&mut Fields::new(&mut line));
        }
        self.text.push('\n');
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

/// The fields of one line.
struct Line<'a> {
    text: &'a mut String,
    seen: &'a mut Vec<u64>,
    names: Names<'a>,
    minted: &'a [&'static str],
}

impl Line<'_> {
    /// `name` when the line keeps it, written after the gap that parts two fields.
    fn begin(&mut self, name: &'static str) -> bool {
        let kept = self.names.keeps(name);
        if kept {
            self.text.push_str("  ");
            self.text.push_str(name);
        }
        kept
    }

    /// The place `identity` first appeared at in the record, from 1.
    fn place(&mut self, identity: u64) -> usize {
        let met = self.seen.iter().position(|seen| *seen == identity);
        met.unwrap_or_else(|| {
            self.seen.push(identity);
            self.seen.len() - 1
        }) + 1
    }
}

impl Sink for Line<'_> {
    fn field(&mut self, field: Field<'_>) {
        if !self.begin(field.name) {
            return;
        }
        if self.minted.contains(&field.name) {
            if let Value::Uint(identity) = field.value {
                let place = self.place(identity);
                write_one_line(self.text, format_args!("=#{place}"));
            }
            return;
        }
        if !matches!(field.value, Value::Link(_)) {
            write_one_line(self.text, format_args!("={}", field.value));
        }
    }

    fn seq(&mut self, name: &'static str, _: Meta<'_>, items: &dyn Seq) {
        if !self.begin(name) {
            return;
        }
        let minted = self.minted.contains(&name);
        self.text.push_str("=[");
        let mut written = 0_usize;
        items.each(&mut |item| {
            if written > 0 {
                self.text.push_str(", ");
            }
            written += 1;
            match item {
                Value::Uint(identity) if minted => {
                    let place = self.place(identity);
                    write_one_line(self.text, format_args!("#{place}"));
                }
                // An identity with no place to print: the item is counted, not named.
                Value::Link(_) => self.text.push('_'),
                _ if minted => self.text.push('_'),
                item => write_one_line(self.text, format_args!("{item}")),
            }
        });
        self.text.push(']');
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
