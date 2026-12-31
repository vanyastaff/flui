//! Whatever a list paints inside its viewport stays within a screen
//! reader's reach, however the content is nested, merged, moved or clipped:
//! AccessKit's filter, reading the `clips_children` flags assembly publishes,
//! never leaves out a node whose content is painted in view.
//!
//! The rows are generated. Every width is the viewport's, so where content is
//! painted is a matter of vertical intervals the generator works out itself,
//! from layout, translations and clips, without reading the semantics tree it
//! checks.

use flui_foundation::geometry::Size;
use flui_foundation::testing::goals::Goals;
use flui_semantics::SemanticsRole;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_view::{BoxedView, View, ViewExt as _};
use flui_widgets::{
    ClipRect, Column, CustomScrollView, ListView, MergeSemantics, Semantics, SingleChildScrollView,
    SizedBox, SliverList, SliverPadding, SliverToBoxAdapter, Transform,
};
use proptest::prelude::*;
use std::rc::Rc;

const VIEWPORT: f64 = 100.0;

/// `screen` in a window, as large as it likes up to 400 pixels.
fn loose(screen: impl View) -> Constrain {
    Constrain::loose(Size::new(400.0, 400.0)).child(screen)
}

/// A piece of generated content.
#[derive(Debug, Clone)]
enum Content {
    /// A labelled box: a node of its own, or, without `container`, merged
    /// into the nearest node above it.
    Leaf { height: f64, container: bool },
    /// A box holding a column: a labelled container, an unlabelled one (a
    /// generic container AccessKit looks through), or no node at all.
    Group {
        node: GroupNode,
        children: Vec<Content>,
    },
    /// Its content painted `dy` from where it is laid out. `moved_dy` is
    /// where the second frame paints it.
    Translate {
        dy: f64,
        moved_dy: f64,
        child: Box<Content>,
    },
    /// Its content clipped to its own box.
    Clip(Box<Content>),
    /// Its content merged into one node.
    Merge(Box<Content>),
}

#[derive(Debug, Clone, Copy)]
enum GroupNode {
    Labelled,
    Unlabelled,
    None,
}

impl Content {
    /// How many labels the content declares.
    fn labels(&self) -> usize {
        match self {
            Self::Leaf { .. } => 1,
            Self::Group { node, children } => {
                usize::from(matches!(node, GroupNode::Labelled))
                    + children.iter().map(Self::labels).sum::<usize>()
            }
            Self::Translate { child, .. } | Self::Clip(child) | Self::Merge(child) => {
                child.labels()
            }
        }
    }

    fn height(&self) -> f64 {
        match self {
            Self::Leaf { height, .. } => *height,
            Self::Group { children, .. } => children.iter().map(Self::height).sum(),
            Self::Translate { child, .. } | Self::Clip(child) | Self::Merge(child) => {
                child.height()
            }
        }
    }

    /// The view, with the translations of the first frame or, `moved`, the
    /// second; leaves are numbered in preorder from `next`.
    fn view(&self, moved: bool, next: &mut usize) -> BoxedView {
        match self {
            Self::Leaf { height, container } => {
                let label = token(*next);
                *next += 1;
                Semantics::new()
                    .container(*container)
                    .label(label)
                    .child(SizedBox::new(VIEWPORT, *height))
                    .boxed()
            }
            Self::Group { node, children } => {
                let column = SizedBox::new(VIEWPORT, self.height()).child(Column::new(
                    children
                        .iter()
                        .map(|child| child.view(moved, next))
                        .collect::<Vec<BoxedView>>(),
                ));
                match node {
                    GroupNode::Labelled => {
                        let label = token(*next);
                        *next += 1;
                        Semantics::new()
                            .container(true)
                            .label(label)
                            .child(column)
                            .boxed()
                    }
                    GroupNode::Unlabelled => Semantics::new().container(true).child(column).boxed(),
                    GroupNode::None => column.boxed(),
                }
            }
            Self::Translate {
                dy,
                moved_dy,
                child,
            } => Transform::translate(0.0, if moved { *moved_dy } else { *dy })
                .child(child.view(moved, next))
                .boxed(),
            Self::Clip(child) => ClipRect::new().child(child.view(moved, next)).boxed(),
            Self::Merge(child) => MergeSemantics::new().child(child.view(moved, next)).boxed(),
        }
    }

    /// The labels whose content is painted with an area inside `clip`, for
    /// content laid out at `top` and painted `shift` from there; leaves are
    /// numbered as [`view`](Self::view) numbers them.
    fn painted(
        &self,
        moved: bool,
        top: f64,
        shift: f64,
        clip: (f64, f64),
        next: &mut usize,
        out: &mut Vec<String>,
    ) {
        match self {
            Self::Leaf { height, .. } => {
                let start = (top + shift).max(clip.0);
                let end = (top + shift + height).min(clip.1);
                if end > start {
                    out.push(token(*next));
                }
                *next += 1;
            }
            Self::Group { node, children } => {
                let mut at = top;
                for child in children {
                    child.painted(moved, at, shift, clip, next, out);
                    at += child.height();
                }
                if let GroupNode::Labelled = node {
                    // The group's own label is painted where the group is.
                    let start = (top + shift).max(clip.0);
                    let end = (top + shift + self.height()).min(clip.1);
                    if end > start {
                        out.push(token(*next));
                    }
                    *next += 1;
                }
            }
            Self::Translate {
                dy,
                moved_dy,
                child,
            } => {
                let dy = if moved { *moved_dy } else { *dy };
                child.painted(moved, top, shift + dy, clip, next, out);
            }
            Self::Clip(child) => {
                let clip = (
                    clip.0.max(top + shift),
                    clip.1.min(top + shift + child.height()),
                );
                child.painted(moved, top, shift, clip, next, out);
            }
            Self::Merge(child) => child.painted(moved, top, shift, clip, next, out),
        }
    }
}

/// A label no other label contains.
fn token(index: usize) -> String {
    format!("<{index}>")
}

fn content() -> impl Strategy<Value = Content> {
    let leaf = (
        prop_oneof![Just(10.0), Just(20.0), Just(50.0)],
        any::<bool>(),
    )
        .prop_map(|(height, container)| Content::Leaf { height, container });
    leaf.prop_recursive(4, 24, 3, |inner| {
        let offset = prop_oneof![
            Just(0.0),
            Just(-130.0),
            Just(-60.0),
            Just(60.0),
            Just(130.0),
        ];
        prop_oneof![
            (
                prop_oneof![
                    Just(GroupNode::Labelled),
                    Just(GroupNode::Unlabelled),
                    Just(GroupNode::None),
                ],
                prop::collection::vec(inner.clone(), 1..4),
            )
                .prop_map(|(node, children)| Content::Group { node, children }),
            (offset.clone(), offset, inner.clone()).prop_map(|(dy, moved_dy, child)| {
                Content::Translate {
                    dy,
                    moved_dy,
                    child: Box::new(child),
                }
            }),
            inner
                .clone()
                .prop_map(|child| Content::Clip(Box::new(child))),
            inner.prop_map(|child| Content::Merge(Box::new(child))),
        ]
    })
}

/// What holds the rows in the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holder {
    /// A list that fills the viewport.
    List,
    /// A list inside padding, below a header that scrolls away with it.
    ListBelowAHeader,
    /// A column of all the rows in a `SingleChildScrollView`.
    ScrollView,
}

impl Holder {
    const ALL: [Self; 3] = [Self::List, Self::ListBelowAHeader, Self::ScrollView];

    /// The height above the first row, and below the last.
    fn around(self) -> (f64, f64) {
        match self {
            Self::List | Self::ScrollView => (0.0, 0.0),
            Self::ListBelowAHeader => (HEADER + PADDING, PADDING),
        }
    }

    fn hold(self, count: usize, row: impl Fn(usize) -> Option<BoxedView> + 'static) -> BoxedView {
        match self {
            Self::List => ListView::builder(count, 50.0, row).boxed(),
            Self::ListBelowAHeader => CustomScrollView::new((
                SliverToBoxAdapter::new().child(SizedBox::new(VIEWPORT, HEADER)),
                SliverPadding::all(PADDING).child(SliverList::new(count, 50.0, Rc::new(row))),
            ))
            .boxed(),
            Self::ScrollView => SingleChildScrollView::new()
                .child(Column::new((0..count).filter_map(row).collect::<Vec<_>>()))
                .boxed(),
        }
    }
}

const HEADER: f64 = 20.0;
const PADDING: f64 = 5.0;

fn screen(holder: Holder, rows: &[Content], moved: bool) -> BoxedView {
    let mut first = 0;
    let rows: Rc<Vec<(Content, usize)>> = Rc::new(
        rows.iter()
            .map(|row| {
                let start = first;
                first += row.labels();
                (row.clone(), start)
            })
            .collect(),
    );
    let count = rows.len();
    SizedBox::new(VIEWPORT, VIEWPORT)
        .child(holder.hold(count, move |index| {
            rows.get(index).map(|(row, first)| {
                let mut next = *first;
                row.view(moved, &mut next)
            })
        }))
        .boxed()
}

fn painted_in_view(holder: Holder, rows: &[Content], moved: bool) -> Vec<String> {
    // The viewport clips its paint only when its rows overflow it; rows that
    // fit it paint their content wherever it lies in the window.
    let (above, below) = holder.around();
    let height = above + rows.iter().map(Content::height).sum::<f64>() + below;
    let clip = if height > VIEWPORT {
        (0.0, VIEWPORT)
    } else {
        (f64::NEG_INFINITY, f64::INFINITY)
    };
    let mut next = 0;
    let mut out = Vec::new();
    let mut top = above;
    for row in rows {
        row.painted(moved, top, 0.0, clip, &mut next, &mut out);
        top += row.height();
    }
    out
}

/// The labels of the nodes AccessKit's filter keeps, reading the published
/// `clips_children` flags or, `clipping` false, with every flag cleared.
fn reached(t: &mut Tester, clipping: bool) -> Vec<String> {
    use accesskit_consumer::{FilterResult, common_filter};

    let mut update = t.platform().accessibility_tree().raw().clone();
    if !clipping {
        for (_, node) in &mut update.nodes {
            node.clear_clips_children();
        }
    }
    let tree = accesskit_consumer::Tree::new(update, true);
    let mut labels = Vec::new();
    let mut pending = vec![tree.state().root()];
    while let Some(node) = pending.pop() {
        if common_filter(&node) == FilterResult::ExcludeSubtree {
            continue;
        }
        labels.extend(node.label());
        pending.extend(node.children());
    }
    labels
}

/// What a [`check`] had before it: the labels it held to, and whether a clip hides any.
struct Checked {
    held: usize,
    clipped: bool,
}

/// Every label painted in view that the filter reaches without the flags
/// (hidden content aside) it also reaches with them.
fn check(
    t: &mut Tester,
    holder: Holder,
    rows: &[Content],
    moved: bool,
) -> Result<Checked, TestCaseError> {
    let unclipped = reached(t, false);
    let reached = reached(t, true);
    let mut checked = Checked {
        held: 0,
        clipped: reached.len() < unclipped.len(),
    };
    for label in painted_in_view(holder, rows, moved) {
        if !unclipped.iter().any(|node| node.contains(&label)) {
            continue;
        }
        prop_assert!(
            reached.iter().any(|node| node.contains(&label)),
            "{label} is painted in view but out of a reader's reach; reached {reached:?}"
        );
        checked.held += 1;
    }
    Ok(checked)
}

/// Built, moved and moved back: each pass keeps what it can and describes the
/// rest, the second one deciding from the containment the first one recorded,
/// and the debug check holds each tree to one assembled whole.
#[test]
fn content_painted_in_view_stays_in_a_readers_reach() {
    let goals = Goals::new();
    let held = goals.must("a label painted in view was looked for");
    let clipped = goals.must("a clip took a label out of a reader's reach");
    proptest!(ProptestConfig::with_cases(256), |(
        rows in prop::collection::vec(content(), 1..6),
        holder in prop::sample::select(&Holder::ALL[..]),
    )| {
        let mut t = Tester::mount(loose(screen(holder, &rows, false)));
        t.pump();
        for (at, moved) in [false, true, false].into_iter().enumerate() {
            if at > 0 {
                t.replace_root(loose(screen(holder, &rows, moved)));
                t.pump();
            }
            let checked = check(&mut t, holder, &rows, moved)?;
            held.reach_if(checked.held > 0);
            clipped.reach_if(checked.clipped);
        }
        t.finish();
    });
}

/// A list or a column that does not fill its viewport, and rows cut by its edge, leave a reader
/// at the first row past the edge as a list that fills it does: what is kept built past that is
/// out of reach. The rows hold two nodes each, and the edge falls between them in a row.
#[test]
fn a_reader_stops_at_the_first_row_past_the_edge() {
    for holder in Holder::ALL {
        let row = |index: usize| {
            let line = |part: usize| {
                Semantics::new()
                    .container(true)
                    .label(format!("row {index}.{part}"))
                    .child(SizedBox::new(VIEWPORT, 20.0))
                    .boxed()
            };
            (index < 40).then(|| {
                Semantics::new()
                    .container(true)
                    .label(format!("row {index}"))
                    .child(Column::new(vec![line(0), line(1)]))
                    .boxed()
            })
        };
        let mut t = Tester::mount(loose(
            SizedBox::new(VIEWPORT, VIEWPORT).child(holder.hold(40, row)),
        ));
        t.pump();
        let mut rows = |clipping| {
            let mut rows: Vec<String> = reached(&mut t, clipping)
                .into_iter()
                .filter(|label| label.starts_with("row ") && !label.contains('.'))
                .collect();
            rows.sort();
            rows
        };
        // The third row starts at 80, or 105 below the header and the padding.
        let expected: &[&str] = match holder {
            Holder::List | Holder::ScrollView => &["row 0", "row 1", "row 2", "row 3"],
            Holder::ListBelowAHeader => &["row 0", "row 1", "row 2"],
        };
        assert_eq!(rows(true), expected, "{holder:?}");
        assert!(
            rows(false).len() > expected.len(),
            "{holder:?}: more rows are built past the edge than a reader reaches"
        );
        t.finish();
    }
}

/// Where the clip leaves nothing of any child of a node, a reader still finds them: AccessKit
/// keeps a child past the edge only beside one in view. The edge falls in the room above the
/// text of a list's last row, and a scroll view opens on content that says nothing.
#[test]
fn a_reader_reaches_what_lies_past_the_edge_where_nothing_beside_it_is_in_view() {
    let line = |label: &str| {
        Semantics::new()
            .container(true)
            .label(label)
            .child(SizedBox::new(VIEWPORT, 20.0))
            .boxed()
    };
    let spaced = |space: f64, last: BoxedView| {
        Column::new(vec![SizedBox::new(VIEWPORT, space).boxed(), last]).boxed()
    };
    let last_row = Semantics::new()
        .container(true)
        .role(SemanticsRole::ListItem)
        .child(spaced(16.0, line("last")))
        .boxed();
    let first = Semantics::new()
        .container(true)
        .label("first")
        .child(SizedBox::new(VIEWPORT, 90.0))
        .boxed();
    let screens = [
        ("a padded last row", vec![first, last_row]),
        ("silent content first", vec![spaced(150.0, line("last"))]),
    ];
    for (name, rows) in screens {
        let mut t = Tester::mount(loose(
            SizedBox::new(VIEWPORT, VIEWPORT)
                .child(SingleChildScrollView::new().child(Column::new(rows))),
        ));
        t.pump();
        let reached = reached(&mut t, true);
        assert!(
            reached.iter().any(|label| label == "last"),
            "{name}: {reached:?}"
        );
        t.finish();
    }
}
