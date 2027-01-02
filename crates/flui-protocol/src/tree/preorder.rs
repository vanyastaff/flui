//! Trees as one flat list, each node with its depth: the form a tree crosses the wire in, and the one
//! it is read in on either side.
//!
//! A node nested in its parent makes a document as deep as the tree, and a reader of JSON gives up at
//! a depth; the nested value is as deep in memory, where a clone, a comparison or a drop takes a
//! stack frame for each level. A list has neither limit, and is one allocation where a nested tree is
//! one for each node with children.

use std::fmt;
use std::iter::FusedIterator;
use std::ops::Deref;

/// Trees in the order they are read: a node, then all that is below its first child, then all that is
/// below its second. Each node carries its depth, so the list says the whole shape.
///
/// A depth that skips a level has no parent to be under, so there is no way to write one: a tree is
/// made by [`Preorder::under`] or by a [`PreorderWriter`], and a list read from the wire that holds one
/// is refused.
///
/// ```
/// use flui_protocol::tree::Preorder;
///
/// let menu = Preorder::under("menu", [Preorder::leaf("open"), Preorder::leaf("save")]);
/// let window = Preorder::under("window", [menu, Preorder::leaf("status")]);
/// let root = window.first().expect("it has a root");
/// let below: Vec<_> = root.children().map(|child| *child).collect();
/// assert_eq!(below, ["menu", "status"]);
/// let indented: Vec<_> = window.iter().map(|node| (node.depth(), *node)).collect();
/// assert_eq!(
///     indented,
///     [(0, "window"), (1, "menu"), (2, "open"), (2, "save"), (1, "status")],
/// );
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema), schemars(inline))]
pub struct Preorder<T> {
    nodes: Vec<PlacedNode<T>>,
}

/// A node and where it stands in its tree.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(rename = "{T}InTree"))]
struct PlacedNode<T> {
    /// How many levels the node is below the root of its tree, which is at 0. Its parent is the last
    /// node before it that is a level higher.
    depth: u32,
    /// The place after the last node below it.
    #[cfg_attr(feature = "serde", serde(skip))]
    end: usize,
    #[cfg_attr(feature = "serde", serde(flatten))]
    node: T,
}

#[cfg(feature = "serde")]
impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for PlacedNode<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PlacedNodeVisitor<T>(std::marker::PhantomData<T>);

        impl<'de, T: serde::Deserialize<'de>> serde::de::Visitor<'de> for PlacedNodeVisitor<T> {
            type Value = PlacedNode<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a tree node object carrying `depth`")
            }

            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut depth: Option<u32> = None;
                let node = T::deserialize(FlatNodeDeserializer {
                    map: &mut map,
                    depth: &mut depth,
                })?;
                while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "depth" {
                        if depth.is_some() {
                            return Err(serde::de::Error::duplicate_field("depth"));
                        }
                        depth = Some(map.next_value()?);
                    } else {
                        map.next_value::<serde::de::IgnoredAny>()?;
                    }
                }
                let depth = depth.ok_or_else(|| serde::de::Error::missing_field("depth"))?;
                Ok(PlacedNode {
                    depth,
                    end: 0,
                    node,
                })
            }
        }

        struct FlatNodeDeserializer<'a, M> {
            map: &'a mut M,
            depth: &'a mut Option<u32>,
        }

        impl<'de, M: serde::de::MapAccess<'de>> serde::Deserializer<'de> for FlatNodeDeserializer<'_, M> {
            type Error = M::Error;

            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_map(ExtractingMap {
                    map: self.map,
                    depth: self.depth,
                })
            }

            fn deserialize_unit<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_unit()
            }

            fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(
                self,
                _name: &'static str,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_unit()
            }

            fn deserialize_ignored_any<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_unit()
            }

            fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(
                self,
                _name: &'static str,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_newtype_struct(self)
            }

            fn deserialize_option<V: serde::de::Visitor<'de>>(
                self,
                visitor: V,
            ) -> Result<V::Value, Self::Error> {
                visitor.visit_some(self)
            }

            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
                bytes byte_buf seq tuple tuple_struct map struct enum identifier
            }
        }

        struct ExtractingMap<'a, M> {
            map: &'a mut M,
            depth: &'a mut Option<u32>,
        }

        impl<'de, M: serde::de::MapAccess<'de>> serde::de::MapAccess<'de> for ExtractingMap<'_, M> {
            type Error = M::Error;

            fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(
                &mut self,
                seed: K,
            ) -> Result<Option<K::Value>, Self::Error> {
                while let Some(key) = self.map.next_key::<std::borrow::Cow<'de, str>>()? {
                    if key == "depth" {
                        if self.depth.is_some() {
                            return Err(serde::de::Error::duplicate_field("depth"));
                        }
                        *self.depth = Some(self.map.next_value()?);
                        continue;
                    }
                    return match key {
                        std::borrow::Cow::Borrowed(borrowed) => seed
                            .deserialize(serde::de::value::BorrowedStrDeserializer::new(borrowed))
                            .map(Some),
                        std::borrow::Cow::Owned(owned) => seed
                            .deserialize(serde::de::value::StringDeserializer::new(owned))
                            .map(Some),
                    };
                }
                Ok(None)
            }

            fn next_value_seed<V: serde::de::DeserializeSeed<'de>>(
                &mut self,
                seed: V,
            ) -> Result<V::Value, Self::Error> {
                self.map.next_value_seed(seed)
            }

            fn size_hint(&self) -> Option<usize> {
                self.map.size_hint()
            }
        }

        deserializer.deserialize_map(PlacedNodeVisitor(std::marker::PhantomData))
    }
}

impl<T> Preorder<T> {
    /// No trees.
    #[must_use]
    pub const fn new() -> Self {
        Self { nodes: Vec::new() }
    }

    /// One node with nothing below it.
    #[must_use]
    pub fn leaf(node: T) -> Self {
        Self::under(node, [])
    }

    /// A tree: `node`, and `below` it the trees given, in their order.
    #[must_use]
    pub fn under(node: T, below: impl IntoIterator<Item = Self>) -> Self {
        let mut writer = PreorderWriter::new();
        writer.open(node);
        for trees in below {
            writer.write(trees);
        }
        writer.finish()
    }

    /// How many nodes there are.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether there are none.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The first node: the root of the only tree, where there is one.
    #[must_use]
    pub fn first(&self) -> Option<Place<'_, T>> {
        self.iter().next()
    }

    /// The root of each tree.
    #[must_use]
    pub fn roots(&self) -> Siblings<'_, T> {
        Siblings {
            nodes: &self.nodes,
            next: 0,
            end: self.nodes.len(),
        }
    }

    /// Every node, in the order they are read.
    #[must_use]
    pub fn iter(&self) -> Places<'_, T> {
        Places {
            nodes: &self.nodes,
            next: 0,
            end: self.nodes.len(),
        }
    }

    /// Every node, to change what it says. Where each stands in its tree stays as it is.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.nodes
            .iter_mut()
            .map(|placed_node| &mut placed_node.node)
    }

    /// Every node, in the order they are read, without where it stands.
    pub fn into_nodes(self) -> impl ExactSizeIterator<Item = T> {
        self.nodes.into_iter().map(|placed_node| placed_node.node)
    }

    /// Every node with its depth, in the order they are read: what a client builds a tree of its own
    /// from, with no node of the answer copied.
    ///
    /// ```
    /// use flui_protocol::tree::Preorder;
    ///
    /// let window = Preorder::under("window", [Preorder::leaf("menu"), Preorder::leaf("status")]);
    /// let nodes: Vec<_> = window.into_nodes_at_depths().collect();
    /// assert_eq!(nodes, [(0, "window"), (1, "menu"), (1, "status")]);
    /// ```
    pub fn into_nodes_at_depths(self) -> impl ExactSizeIterator<Item = (usize, T)> {
        self.nodes.into_iter().map(|placed_node| {
            (
                usize::try_from(placed_node.depth).unwrap_or(usize::MAX),
                placed_node.node,
            )
        })
    }
}

impl<T> Default for Preorder<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// The trees of each forest, one forest after the other.
impl<T> FromIterator<Preorder<T>> for Preorder<T> {
    fn from_iter<I: IntoIterator<Item = Self>>(forests: I) -> Self {
        let mut writer = PreorderWriter::new();
        for trees in forests {
            writer.write(trees);
        }
        writer.finish()
    }
}

impl<'t, T> IntoIterator for &'t Preorder<T> {
    type Item = Place<'t, T>;
    type IntoIter = Places<'t, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(feature = "serde")]
impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for Preorder<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut nodes = <Vec<PlacedNode<T>>>::deserialize(deserializer)?;
        let mut open: Vec<usize> = Vec::new();
        for at in 0..nodes.len() {
            let depth = usize::try_from(nodes[at].depth).unwrap_or(usize::MAX);
            if depth > open.len() {
                return Err(serde::de::Error::custom(format_args!(
                    "node {at} of a tree is at depth {depth}, where {} is the deepest it can be",
                    open.len()
                )));
            }
            for closed in open.drain(depth..) {
                nodes[closed].end = at;
            }
            open.push(at);
        }
        let end = nodes.len();
        for closed in open {
            nodes[closed].end = end;
        }
        Ok(Self { nodes })
    }
}

/// Writes trees as they are walked: [`open`](Self::open) a node when the walk comes to it,
/// [`close`](Self::close) it when the walk has been through what is below it.
///
/// ```
/// use flui_protocol::tree::{Preorder, PreorderWriter};
///
/// let mut writer = PreorderWriter::new();
/// writer.open("list");
/// for row in ["first", "second"] {
///     writer.open(row);
///     writer.close();
/// }
/// let written = writer.finish();
/// assert_eq!(
///     written,
///     Preorder::under("list", [Preorder::leaf("first"), Preorder::leaf("second")]),
/// );
/// ```
#[derive(Debug, Clone)]
pub struct PreorderWriter<T> {
    nodes: Vec<PlacedNode<T>>,
    /// The nodes the walk is inside, the innermost last.
    open: Vec<usize>,
}

impl<T> PreorderWriter<T> {
    /// Nothing written.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nodes: Vec::new(),
            open: Vec::new(),
        }
    }

    /// Writes `node` below the innermost open one, or as a root where none is open, and opens it.
    pub fn open(&mut self, node: T) {
        self.open.push(self.nodes.len());
        self.nodes.push(PlacedNode {
            depth: depth_of(self.open.len() - 1),
            end: 0,
            node,
        });
    }

    /// Closes the innermost open node: what is written next is beside it. Does nothing where none is
    /// open.
    pub fn close(&mut self) {
        if let Some(at) = self.open.pop() {
            self.nodes[at].end = self.nodes.len();
        }
    }

    /// Writes `trees`, whole, below the innermost open node, or beside the roots where none is open.
    pub fn write(&mut self, trees: Preorder<T>) {
        let (first, depth) = (self.nodes.len(), depth_of(self.open.len()));
        self.nodes
            .extend(trees.nodes.into_iter().map(|placed_node| PlacedNode {
                depth: placed_node.depth.saturating_add(depth),
                end: placed_node.end + first,
                node: placed_node.node,
            }));
    }

    /// The innermost open node, for what is only known once some of what is below it was walked.
    pub fn innermost(&mut self) -> Option<&mut T> {
        let at = *self.open.last()?;
        Some(&mut self.nodes[at].node)
    }

    /// The trees written, every open node closed.
    #[must_use]
    pub fn finish(mut self) -> Preorder<T> {
        while !self.open.is_empty() {
            self.close();
        }
        Preorder { nodes: self.nodes }
    }
}

impl<T> Default for PreorderWriter<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// `levels` as a depth is written: a list of that many open nodes does not fit in memory.
fn depth_of(levels: usize) -> u32 {
    u32::try_from(levels).unwrap_or(u32::MAX)
}

/// A node in its tree: it reads as the node, and says what is around it.
pub struct Place<'t, T> {
    nodes: &'t [PlacedNode<T>],
    at: usize,
}

impl<'t, T> Place<'t, T> {
    /// The node, for as long as the tree lives.
    #[must_use]
    pub fn node(self) -> &'t T {
        &self.nodes[self.at].node
    }

    /// How many levels it is below the root of its tree, which is at 0.
    #[must_use]
    pub fn depth(self) -> usize {
        usize::try_from(self.nodes[self.at].depth).unwrap_or(usize::MAX)
    }

    /// The nodes directly below it.
    #[must_use]
    pub fn children(self) -> Siblings<'t, T> {
        Siblings {
            nodes: self.nodes,
            next: self.at + 1,
            end: self.nodes[self.at].end,
        }
    }

    /// The node and all that is below it, in the order they are read.
    #[must_use]
    pub fn subtree(self) -> Places<'t, T> {
        Places {
            nodes: self.nodes,
            next: self.at,
            end: self.nodes[self.at].end,
        }
    }

    /// A copy of the tree the node is the root of.
    #[must_use]
    pub fn to_tree(self) -> Preorder<T>
    where
        T: Clone,
    {
        let end = self.nodes[self.at].end;
        let depth = self.nodes[self.at].depth;
        let nodes = self.nodes[self.at..end]
            .iter()
            .map(|placed_node| PlacedNode {
                depth: placed_node.depth - depth,
                end: placed_node.end - self.at,
                node: placed_node.node.clone(),
            })
            .collect();
        Preorder { nodes }
    }
}

impl<T> Clone for Place<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Place<'_, T> {}

impl<T> Deref for Place<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.node()
    }
}

/// The node, without the rest of its tree.
impl<T: fmt::Debug> fmt::Debug for Place<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.node().fmt(f)
    }
}

/// Nodes one after the other in the order they are read: [`Preorder::iter`], [`Place::subtree`].
#[derive(Debug)]
pub struct Places<'t, T> {
    nodes: &'t [PlacedNode<T>],
    next: usize,
    end: usize,
}

impl<'t, T> Iterator for Places<'t, T> {
    type Item = Place<'t, T>;

    fn next(&mut self) -> Option<Self::Item> {
        let at = (self.next < self.end).then_some(self.next)?;
        self.next += 1;
        let nodes = self.nodes;
        Some(Place { nodes, at })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.end - self.next;
        (left, Some(left))
    }
}

impl<T> ExactSizeIterator for Places<'_, T> {}
impl<T> FusedIterator for Places<'_, T> {}

impl<T> Clone for Places<'_, T> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

/// Nodes with one parent, or the roots: [`Place::children`], [`Preorder::roots`].
#[derive(Debug)]
pub struct Siblings<'t, T> {
    nodes: &'t [PlacedNode<T>],
    next: usize,
    end: usize,
}

impl<'t, T> Iterator for Siblings<'t, T> {
    type Item = Place<'t, T>;

    fn next(&mut self) -> Option<Self::Item> {
        let at = (self.next < self.end).then_some(self.next)?;
        let nodes = self.nodes;
        self.next = nodes[at].end;
        Some(Place { nodes, at })
    }
}

impl<T> FusedIterator for Siblings<'_, T> {}

impl<T> Clone for Siblings<'_, T> {
    fn clone(&self) -> Self {
        Self { ..*self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `a(b(c, d), e), f`.
    fn forest() -> Preorder<char> {
        let leaf = Preorder::leaf;
        let b = Preorder::under('b', [leaf('c'), leaf('d')]);
        [Preorder::under('a', [b, leaf('e')]), leaf('f')]
            .into_iter()
            .collect()
    }

    fn written(places: impl Iterator<Item = char>) -> String {
        places.collect()
    }

    #[test]
    fn each_node_says_what_is_around_it() {
        let forest = forest();
        let around: Vec<(char, usize, String, String)> = forest
            .iter()
            .map(|node| {
                (
                    *node,
                    node.depth(),
                    written(node.children().map(|child| *child)),
                    written(node.subtree().map(|below| *below)),
                )
            })
            .collect();
        let row = |node, depth, children: &str, subtree: &str| {
            (node, depth, children.to_owned(), subtree.to_owned())
        };
        assert_eq!(
            around,
            [
                row('a', 0, "be", "abcde"),
                row('b', 1, "cd", "bcd"),
                row('c', 2, "", "c"),
                row('d', 2, "", "d"),
                row('e', 1, "", "e"),
                row('f', 0, "", "f"),
            ]
        );
        assert_eq!(written(forest.roots().map(|root| *root)), "af");
        let b = forest.iter().nth(1).expect("the second node");
        assert_eq!(b.to_tree(), {
            Preorder::under('b', [Preorder::leaf('c'), Preorder::leaf('d')])
        });
    }

    #[test]
    fn a_walk_writes_the_tree_it_walked() {
        let mut writer = PreorderWriter::new();
        // Closing what is not open changes nothing.
        writer.close();
        for step in "a b c . d . . e . . f".split(' ') {
            match step {
                "." => writer.close(),
                node => writer.open(node.chars().next().expect("a letter")),
            }
        }
        assert_eq!(writer.innermost(), Some(&mut 'f'));
        assert_eq!(writer.finish(), forest());
    }

    /// A tree of any depth is written, compared, copied, read and dropped on the stack of a test.
    #[cfg(feature = "serde")]
    #[test]
    fn a_tree_as_deep_as_it_is_long_is_written_and_read() {
        #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        struct Numbered {
            id: u32,
        }
        let depth = 200_000;
        let mut writer = PreorderWriter::new();
        for id in 0..depth {
            writer.open(Numbered { id });
        }
        let tree = writer.finish();
        let text = serde_json::to_string(&tree).expect("it is written");
        let read: Preorder<Numbered> = serde_json::from_str(&text).expect("it is read");
        assert_eq!(read, tree);
        let last = read.iter().last().expect("a node");
        assert_eq!((last.id, last.depth()), (depth - 1, 199_999));
    }

    /// What the wire holds is a tree or is refused: a node is at most one level below the one before
    /// it, and the first is a root.
    #[cfg(feature = "serde")]
    #[test]
    fn a_depth_with_no_parent_is_refused() {
        #[derive(Debug, PartialEq, serde::Deserialize)]
        struct Named {
            name: char,
        }
        let read = |depths: &[u32]| {
            let nodes: Vec<serde_json::Value> = depths
                .iter()
                .zip('a'..)
                .map(|(depth, name)| serde_json::json!({"depth": depth, "name": name}))
                .collect();
            serde_json::from_value::<Preorder<Named>>(nodes.into())
        };
        for tree in [&[][..], &[0], &[0, 0], &[0, 1, 2, 1, 0]] {
            let read = read(tree).expect("a tree");
            let depths: Vec<usize> = read.iter().map(Place::depth).collect();
            let sent: Vec<usize> = tree.iter().map(|depth| *depth as usize).collect();
            assert_eq!(depths, sent);
        }
        for (refused, at) in [
            (&[1][..], 0),
            (&[0, 2], 1),
            (&[0, 1, 0, 2], 3),
            (&[0, u32::MAX], 1),
        ] {
            let error = read(refused)
                .expect_err("no parent for one of them")
                .to_string();
            assert!(error.contains(&format!("node {at} of a tree")), "{error}");
        }
        let no_depth = serde_json::from_str::<Preorder<Named>>(r#"[{"name": "a"}]"#);
        assert!(no_depth.is_err(), "a node says its depth");
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_node_reads_its_depth_wherever_it_stands_and_refuses_duplicates_or_unknown_fields() {
        #[derive(Debug, PartialEq, Eq, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct StrictNode {
            id: u32,
            label: String,
        }

        let ordered = r#"[
            {"depth": 0, "id": 1, "label": "first"},
            {"id": 2, "depth": 1, "label": "middle"},
            {"id": 3, "label": "last", "depth": 1}
        ]"#;
        let read: Preorder<StrictNode> =
            serde_json::from_str(ordered).expect("depth anywhere in the map");
        let pairs: Vec<(usize, u32)> = read.iter().map(|place| (place.depth(), place.id)).collect();
        assert_eq!(pairs, [(0, 1), (1, 2), (1, 3)]);

        let duplicate_depth = serde_json::from_str::<Preorder<StrictNode>>(
            r#"[{"depth": 0, "id": 1, "label": "a", "depth": 0}]"#,
        );
        assert!(duplicate_depth.is_err(), "duplicate depth is refused");

        let unknown_field = serde_json::from_str::<Preorder<StrictNode>>(
            r#"[{"depth": 0, "id": 1, "label": "a", "extra": true}]"#,
        );
        assert!(
            unknown_field.is_err(),
            "strict inner struct still refuses unknown fields"
        );
    }
}
