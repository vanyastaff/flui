//! The four trees of an app as the inspector holds them: one shape for all of them, built once on
//! the thread that reads the app, and what joins a node of one to its counterpart in another.
//!
//! The render tree is what joins them: an element names the render object it made, a layer the one
//! it was painted for, and an accessibility node is numbered as the one that published it. So every
//! node here knows the render object it stands for, and a counterpart is looked up through it.

use std::sync::Arc;

use flui_driver::protocol::geometry::{LogicalPoint, LogicalRect, LogicalSize};
use flui_driver::protocol::inspect::{
    InspectHandle, InspectNode, InspectReading, InspectShown, InspectValue,
};
use flui_driver::protocol::session::Epoch;
use flui_driver::protocol::tree::{ElementId, ElementRef, Node, Tree as Snapshot, WindowId};
use rustc_hash::FxHashMap;

/// One of the trees an app answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TreeKind {
    /// The elements, one for each widget.
    Widgets,
    /// The objects that lay out and paint.
    Render,
    /// The layers the last frame was composited from.
    Layers,
    /// What a screen reader is told.
    Semantics,
}

impl TreeKind {
    /// The four, in the order a frame makes them.
    pub(crate) const ALL: [Self; 4] = [Self::Widgets, Self::Render, Self::Layers, Self::Semantics];

    /// What the inspector calls the tree.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Widgets => "Widgets",
            Self::Render => "Render",
            Self::Layers => "Layers",
            Self::Semantics => "Semantics",
        }
    }

    /// Which of its nodes are listed where of the widgets the ones `widgets` are.
    pub(crate) const fn listed(self, widgets: ListedNodes) -> ListedNodes {
        match self {
            Self::Widgets => widgets,
            Self::Render | Self::Layers | Self::Semantics => ListedNodes::All,
        }
    }
}

/// Which nodes of a tree are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ListedNodes {
    /// Every node.
    All,
    /// The widgets the application's own code made.
    Own,
}

/// One window of one run of an app: where a node's name means that node. Another window numbers its
/// own from the start, and so does the app once it is started again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stage {
    /// None for a trace and a saved time line, which are of one run.
    pub(crate) run: Option<Epoch>,
    pub(crate) window: WindowId,
}

/// A node's name on its [`Stage`]: the same node has the same one in every reading.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Handle {
    /// An element, a render object or a layer.
    Inspected(InspectHandle),
    /// An accessibility node.
    Element(ElementId),
}

impl std::fmt::Display for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inspected(handle) => handle.fmt(f),
            Self::Element(element) => element.fmt(f),
        }
    }
}

/// A node a person chose or points at, by which every later reading finds it: on its own stage
/// alone, and through its render object in a tree that does not hold it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pick {
    stage: Stage,
    handle: Handle,
    object: Option<InspectHandle>,
}

impl Pick {
    /// `element` of the window that a trace holds.
    pub(crate) const fn recorded(element: ElementRef) -> Self {
        Self {
            stage: Stage {
                run: None,
                window: element.window,
            },
            handle: Handle::Element(element.element),
            object: None,
        }
    }

    /// The window it is in.
    pub(crate) const fn window(&self) -> WindowId {
        self.stage.window
    }

    /// Its name on its stage.
    pub(crate) const fn handle(&self) -> &Handle {
        &self.handle
    }

    /// Whether `other` is the same node, picked from whichever reading.
    pub(crate) fn is_same_node(&self, other: &Self) -> bool {
        self.stage == other.stage && self.handle == other.handle
    }
}

/// One node of a tree.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Item {
    /// Its name in the app.
    pub(crate) handle: Handle,
    /// What it is: a widget's, a render object's or a layer's type, or an accessibility role.
    pub(crate) kind: String,
    /// The text it shows or is announced by.
    pub(crate) text: Option<String>,
    /// Whether the application's own code made it, rather than a widget of a library.
    pub(crate) is_own: bool,
    /// The render object it stands for: the one it names, or for a widget that made none the first
    /// one below it.
    pub(crate) render: Option<InspectHandle>,
    /// Whether it names [`Self::render`] itself.
    names_render: bool,
    /// Where it is in the window, and what of it can be seen.
    pub(crate) shown: Option<InspectShown>,
    /// Children the app left out of its answer.
    pub(crate) omitted_children: u32,
}

/// An item and where it stands in its tree.
#[derive(Debug, PartialEq)]
struct PlacedItem {
    item: Item,
    parent: Option<usize>,
    /// The index one past its last descendant.
    end: usize,
}

/// One tree of an app, read once, its nodes in preorder.
#[derive(Debug, PartialEq)]
pub(crate) struct Tree {
    stage: Stage,
    nodes: Vec<PlacedItem>,
    index: FxHashMap<Handle, usize>,
    /// The item that names a render object, the first in preorder where several do.
    by_render: FxHashMap<InspectHandle, usize>,
}

impl Tree {
    /// A tree of `stage` with no node.
    pub(crate) fn empty(stage: Stage) -> Self {
        Self {
            stage,
            nodes: Vec::new(),
            index: FxHashMap::default(),
            by_render: FxHashMap::default(),
        }
    }

    /// `item`, one of its own, as a person picks it.
    pub(crate) fn pick(&self, item: &Item) -> Pick {
        Pick {
            stage: self.stage,
            handle: item.handle.clone(),
            object: item.render.clone(),
        }
    }

    /// How many nodes it has.
    pub(crate) const fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The items in preorder.
    pub(crate) fn items(&self) -> impl ExactSizeIterator<Item = &Item> {
        self.nodes.iter().map(|placed_item| &placed_item.item)
    }

    /// The item at `index` in preorder.
    ///
    /// # Panics
    ///
    /// When the tree has no such item.
    pub(crate) fn item(&self, index: usize) -> &Item {
        &self.nodes[index].item
    }

    /// Where `handle` is in preorder, if the tree has it.
    pub(crate) fn index_of(&self, handle: &Handle) -> Option<usize> {
        self.index.get(handle).copied()
    }

    /// The item `handle` names.
    pub(crate) fn get(&self, handle: &Handle) -> Option<&Item> {
        self.index_of(handle).map(|index| self.item(index))
    }

    /// The parent of the item at `index`.
    pub(crate) fn parent(&self, index: usize) -> Option<usize> {
        self.nodes[index].parent
    }

    /// The item at `index`, then its ancestors, the root last.
    fn upwards(&self, index: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(Some(index), |&at| self.parent(at))
    }

    /// The item `listed_nodes` that shows where the item at `index` is: that one itself, or the
    /// closest listed one above it.
    fn nearest(&self, index: usize, listed_nodes: ListedNodes) -> Option<&Item> {
        self.upwards(index)
            .map(|at| self.item(at))
            .find(|item| listed_nodes == ListedNodes::All || item.is_own)
    }

    /// The tree of `nodes`, given in preorder with their depths, of `stage`.
    fn planted(stage: Stage, nodes: impl Iterator<Item = (usize, Item)>) -> Self {
        let mut tree = Self::empty(stage);
        // The items the walk is inside, the innermost last.
        let mut open: Vec<usize> = Vec::new();
        for (depth, item) in nodes {
            let at = tree.nodes.len();
            for closed in open.drain(depth.min(open.len())..) {
                tree.nodes[closed].end = at;
            }
            tree.index.insert(item.handle.clone(), at);
            if item.names_render
                && let Some(render) = &item.render
            {
                tree.by_render.entry(render.clone()).or_insert(at);
            }
            tree.nodes.push(PlacedItem {
                item,
                parent: open.last().copied(),
                end: at + 1,
            });
            open.push(at);
        }
        let end = tree.nodes.len();
        for closed in open {
            tree.nodes[closed].end = end;
        }
        tree
    }

    /// The render tree of `stage` that `reading` holds.
    pub(crate) fn of_render_objects(stage: Stage, reading: InspectReading) -> Self {
        let nodes = reading.nodes.into_nodes_at_depths();
        Self::planted(
            stage,
            nodes.map(|(depth, node)| {
                let text = text_field(&node, "text");
                let own = node.id.clone();
                (
                    depth,
                    Item {
                        text,
                        shown: node.shown,
                        ..item(node, Some(own))
                    },
                )
            }),
        )
    }

    /// The widget tree of `reading`, whose elements made the objects of `render`.
    pub(crate) fn of_widgets(reading: InspectReading, render: &Self) -> Self {
        let nodes = reading.nodes.into_nodes_at_depths();
        let mut tree = Self::planted(
            render.stage,
            nodes.map(|(depth, node)| {
                let made = node.links.first().cloned();
                let is_own = is_own(&node);
                (
                    depth,
                    Item {
                        is_own,
                        ..item(node, made)
                    },
                )
            }),
        );
        // From the last item to the first, the next one that names its render object: it stands for
        // an item that names none when it is below that item.
        let mut next: Option<usize> = None;
        for at in (0..tree.nodes.len()).rev() {
            if tree.nodes[at].item.names_render {
                next = Some(at);
            } else if let Some(below) = next.filter(|&below| below < tree.nodes[at].end) {
                let below = tree.nodes[below].item.render.clone();
                tree.nodes[at].item.render = below;
            }
            let item = &mut tree.nodes[at].item;
            let Some(object) = item
                .render
                .clone()
                .and_then(|object| render.get(&Handle::Inspected(object)))
            else {
                continue;
            };
            item.shown = object.shown;
            if item.names_render {
                item.text.clone_from(&object.text);
            }
        }
        tree
    }

    /// The layer tree of `reading`, painted for the objects of `render`.
    pub(crate) fn of_layers(reading: InspectReading, render: &Self) -> Self {
        let nodes = reading.nodes.into_nodes_at_depths();
        Self::planted(
            render.stage,
            nodes.map(|(depth, node)| {
                let painted_for = node.links.first().cloned();
                let shown = render.shows(painted_for.as_ref());
                (
                    depth,
                    Item {
                        shown,
                        ..item(node, painted_for)
                    },
                )
            }),
        )
    }

    /// The accessibility tree of `snapshot`, published by the objects of `render`.
    pub(crate) fn of_semantics(snapshot: Snapshot, render: &Self) -> Self {
        let nodes = snapshot.nodes.into_nodes_at_depths();
        Self::planted(
            render.stage,
            nodes.map(|(depth, node)| {
                let published_by = node.id.render_object();
                let shown = render.shows(published_by.as_ref());
                (depth, announced(node, published_by, shown))
            }),
        )
    }

    /// The accessibility tree of `snapshot`, which a trace holds of the window of `stage` with no other
    /// tree beside it: a node says itself where it is, in pixels of which `scale` are one of the
    /// window's, itself of `size`.
    pub(crate) fn recorded(
        stage: Stage,
        snapshot: Snapshot,
        size: LogicalSize,
        scale: f64,
    ) -> Self {
        let nodes = snapshot.nodes.into_nodes_at_depths();
        Self::planted(
            stage,
            nodes.zip(0..).map(|((depth, node), order)| {
                let shown = node.surface_rect.map(|rect| {
                    let rect = LogicalRect {
                        x: f64::from(rect.x) / scale,
                        y: f64::from(rect.y) / scale,
                        width: f64::from(rect.width) / scale,
                        height: f64::from(rect.height) / scale,
                    };
                    let mut shown = InspectShown::new(rect, order);
                    shown.visible = in_window(rect, size);
                    shown
                });
                (depth, announced(node, None, shown))
            }),
        )
    }

    /// Where the window shows `object`, one of this render tree.
    fn shows(&self, object: Option<&InspectHandle>) -> Option<InspectShown> {
        self.get(&Handle::Inspected(object?.clone()))?.shown
    }

    /// The item that stands for the render object `object` of `render`: the one that names it, or
    /// else the one that names the nearest object above it, whose layer or announcement it is
    /// part of.
    fn standing_for(&self, object: &InspectHandle, render: &Self) -> Option<usize> {
        let at = render.index_of(&Handle::Inspected(object.clone()))?;
        render.upwards(at).find_map(|at| {
            let object = render.item(at).render.as_ref()?;
            self.by_render.get(object).copied()
        })
    }

    /// The items that can be seen at `point`, below none of which another can be seen there: the
    /// ones painted last first.
    fn seen_at(&self, point: LogicalPoint) -> Vec<usize> {
        let mut seen: Vec<(u32, usize)> = Vec::new();
        let mut covered = vec![false; self.nodes.len()];
        for at in (0..self.nodes.len()).rev() {
            let shown = self.item(at).shown;
            let here = shown.filter(|shown| shown.visible.is_some_and(|rect| holds(&rect, point)));
            if let Some(shown) = here
                && !covered[at]
            {
                seen.push((shown.order, at));
            }
            if (here.is_some() || covered[at])
                && let Some(parent) = self.parent(at)
            {
                covered[parent] = true;
            }
        }
        seen.sort_unstable_by(|a, b| b.cmp(a));
        seen.into_iter().map(|(_, at)| at).collect()
    }
}

/// `node` as an item that names the render object `render`.
fn item(node: InspectNode, render: Option<InspectHandle>) -> Item {
    Item {
        handle: Handle::Inspected(node.id),
        kind: node.kind,
        text: None,
        is_own: false,
        names_render: render.is_some(),
        render,
        shown: None,
        omitted_children: node.omitted_children,
    }
}

/// `node`, an accessibility node, published by the render object `render`.
fn announced(node: Node, render: Option<InspectHandle>, shown: Option<InspectShown>) -> Item {
    Item {
        handle: Handle::Element(node.id),
        kind: node.native_role,
        text: node.name.or(node.value).or(node.description),
        is_own: false,
        names_render: render.is_some(),
        render,
        shown,
        omitted_children: node
            .omitted_children
            .map_or(0, |left| u32::try_from(left).unwrap_or(u32::MAX)),
    }
}

/// The string `node` holds in its field `name`.
fn text_field(node: &InspectNode, name: &str) -> Option<String> {
    node.fields
        .iter()
        .find(|field| field.name == name)
        .and_then(|field| match &field.value {
            InspectValue::Str(text) => Some(text.clone()),
            _ => None,
        })
}

/// Whether the application's own code made the widget `node`: the line that called its constructor
/// is the application's, or, for a widget that records no such line, the application declares it.
fn is_own(node: &InspectNode) -> bool {
    text_field(node, "created_at")
        .or_else(|| text_field(node, "declared_at"))
        .is_some_and(|site| is_of_the_application(&site))
}

/// Whether `site`, a `file:line:column` the compiler wrote, is in the application's own workspace.
///
/// The compiler writes a workspace's own files relative to it, and those of a dependency it fetched
/// with their full path. FLUI's checkout is the one workspace whose own files are the framework's
/// too, and there they are its crates.
fn is_of_the_application(site: &str) -> bool {
    let is_full = site.starts_with(['/', '\\']) || site.as_bytes().get(1) == Some(&b':');
    let mut parts = site.split(['/', '\\']);
    let is_framework = matches!(parts.next(), Some("crates"))
        && parts.next().is_some_and(|name| name.starts_with("flui-"));
    !is_full && !is_framework
}

/// Whether `rect` holds `point`, its left and top edges included.
fn holds(rect: &LogicalRect, point: LogicalPoint) -> bool {
    point.x >= rect.x
        && point.y >= rect.y
        && point.x < rect.x + rect.width
        && point.y < rect.y + rect.height
}

/// The part of `rect` inside a window of `size`, where there is one.
fn in_window(rect: LogicalRect, size: LogicalSize) -> Option<LogicalRect> {
    let (left, top) = (rect.x.max(0.0), rect.y.max(0.0));
    let right = (rect.x + rect.width).min(size.width);
    let bottom = (rect.y + rect.height).min(size.height);
    let part = LogicalRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    };
    (right > left && bottom > top).then_some(part)
}

/// Why the app gave none of a part that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// Why, for people.
    pub(crate) why: Arc<str>,
    /// What may have the app give it after all.
    pub(crate) cure: Option<Cure>,
}

/// What may have an app give what it refused, the sooner one last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Cure {
    /// A frame its window shows: a covered window has no layers to read, and no picture.
    AFrame,
    /// A moment: it was too busy.
    AMoment,
}

/// A tree as the app answered it, or why there is none.
pub(crate) type Answer<Why = Refusal> = Result<Arc<Tree>, Why>;

/// Whether two answers are the same tree or say the same. A reading that changed nothing hands its
/// tree on, so no nodes are compared.
pub(crate) fn is_same_answer<Why: PartialEq>(one: &Answer<Why>, other: &Answer<Why>) -> bool {
    match (one, other) {
        (Ok(one), Ok(other)) => Arc::ptr_eq(one, other),
        (Err(one), Err(other)) => one == other,
        _ => false,
    }
}

/// The trees of one reading, and the way from a node of one to its counterpart in another.
#[derive(Debug, Clone)]
pub(crate) struct Forest {
    /// The widgets, read every time: a click on the picture answers with one.
    pub(crate) widgets: Arc<Tree>,
    /// The render objects, read every time: they join the others.
    pub(crate) render: Arc<Tree>,
    /// The layers or the accessibility nodes, when they are what is looked at, or why the app gave
    /// none.
    pub(crate) other: Option<(TreeKind, Answer)>,
}

impl Forest {
    /// The forest of a trace, `elements` alone: its nodes say themselves where they are, as render
    /// objects do.
    pub(crate) fn recorded(elements: Tree) -> Self {
        let elements = Arc::new(elements);
        Self {
            widgets: Arc::new(Tree::empty(elements.stage)),
            render: Arc::clone(&elements),
            other: Some((TreeKind::Semantics, Ok(elements))),
        }
    }

    /// Where the nodes of its trees have their names.
    pub(crate) fn stage(&self) -> Stage {
        self.render.stage
    }

    /// Whether `other` is the same reading's trees, or one's that kept them.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.widgets, &other.widgets)
            && Arc::ptr_eq(&self.render, &other.render)
            && match (&self.other, &other.other) {
                (Some((kind, answer)), Some((other_kind, other_answer))) => {
                    kind == other_kind && is_same_answer(answer, other_answer)
                }
                (None, None) => true,
                _ => false,
            }
    }

    /// The tree `kind`, or why the app gave none; `None` when it was not asked for.
    pub(crate) fn answer(&self, kind: TreeKind) -> Option<Result<&Arc<Tree>, &Refusal>> {
        match kind {
            TreeKind::Widgets => Some(Ok(&self.widgets)),
            TreeKind::Render => Some(Ok(&self.render)),
            TreeKind::Layers | TreeKind::Semantics => self
                .other
                .as_ref()
                .filter(|(read, _)| *read == kind)
                .map(|(_, tree)| tree.as_ref()),
        }
    }

    /// The tree `kind`, if it was read.
    pub(crate) fn tree(&self, kind: TreeKind) -> Option<&Arc<Tree>> {
        self.answer(kind)?.ok()
    }

    /// The item `node` names, in the tree that holds it.
    pub(crate) fn get(&self, node: &Pick) -> Option<&Item> {
        TreeKind::ALL
            .into_iter()
            .filter_map(|kind| self.tree(kind))
            .find_map(|tree| tree.get(&node.handle))
            .filter(|_| node.stage == self.stage())
    }

    /// Where in the tree `kind` the item is that stands for the same thing as `node`: `node` itself
    /// in its own tree. `None` for a node of another stage.
    pub(crate) fn counterpart(&self, node: &Pick, kind: TreeKind) -> Option<usize> {
        if node.stage != self.stage() {
            return None;
        }
        let tree = self.tree(kind)?;
        tree.index_of(&node.handle).or_else(|| {
            // What it stands for now, or, in a reading that does not hold it, when it was picked.
            let object = match self.get(node) {
                Some(item) => item.render.as_ref(),
                None => node.object.as_ref(),
            };
            tree.standing_for(object?, &self.render)
        })
    }

    /// The item of the tree `kind`, as it is listed, that shows where `node` is. Of the widgets the
    /// ones `widgets` are listed; the other trees are listed whole.
    pub(crate) fn listed(
        &self,
        node: &Pick,
        kind: TreeKind,
        widgets: ListedNodes,
    ) -> Option<&Item> {
        let at = self.counterpart(node, kind)?;
        self.tree(kind)?.nearest(at, kind.listed(widgets))
    }

    /// The listed nodes of the tree `kind` a person can mean by `point`, the front one first, as
    /// [`Self::listed`] lists them.
    ///
    /// An object is left out where one it holds can be seen: that one is on the way to it.
    pub(crate) fn listed_at(
        &self,
        point: LogicalPoint,
        kind: TreeKind,
        widgets: ListedNodes,
    ) -> Vec<Pick> {
        let Some(tree) = self.tree(kind) else {
            return Vec::new();
        };
        let mut found: Vec<Pick> = Vec::new();
        for at in self.render.seen_at(point) {
            let object = self.render.pick(self.render.item(at));
            if let Some(item) = self.listed(&object, kind, widgets)
                && !found.iter().any(|found| found.handle == item.handle)
            {
                found.push(tree.pick(item));
            }
        }
        found
    }
}
