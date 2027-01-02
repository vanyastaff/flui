//! The tree that is looked at, as rows to open, point at and select.

use std::rc::Rc;
use std::sync::Arc;

use flui::geometry::Point;
use flui::painting::paint::{Paint, Path};
use flui::painting::typography::{TextOverflow, TextSpan, TextStyle};
use flui::painting::{CustomPaintContext, CustomPainter};
use flui::prelude::*;
use flui::scheduler::PostFrameHandle;
use flui::view::ValueKey;
use flui::widgets::{
    ExcludeSemantics, FocusableSliver, ScrollController, TreeRow, TreeRowExtent, TreeSliver,
    TreeSliverController,
};

use rustc_hash::FxHashMap;

use super::scrolling::{reveal, scroll_to};
use super::{Notice, POINTED};
use crate::look::Look;
use crate::outline::{Chain, Outline};
use crate::tree::{Answer, Handle, Item, ListedNodes, Pick, Stage, Tree, TreeKind, is_same_answer};

/// How high a row is.
const ROW: f64 = 24.0;

/// How far the marker of a node with children is from its name.
const MARKER: f64 = 18.0;

/// The pane of the tree.
#[derive(Clone, PartialEq, StatelessView)]
pub(super) struct TreePane {
    pub(super) look: Look,
}

impl StatelessView for TreePane {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let look = &self.look;
        let kind = look.tree.get(ctx);
        let now = look.scene.get(ctx);
        let scene = match now.scene() {
            Ok(scene) => scene,
            Err(why) => return Notice::new(why).boxed(),
        };
        let forest = &scene.forest;
        let widgets = look.widgets.get(ctx);
        let shown = look.chosen_node(ctx).and_then(|selected| {
            let row = forest.listed(&selected, kind, widgets)?;
            Some(row.handle.clone())
        });
        TreeList {
            look: look.clone(),
            kind,
            stage: ValueKey::new(forest.stage()),
            tree: match forest.answer(kind) {
                Some(answer) => answer.cloned().map_err(|refusal| Arc::clone(&refusal.why)),
                None => Err("Reading the tree…".into()),
            },
            listed_nodes: kind.listed(widgets),
            shown,
            is_here: now.is_here(),
        }
        .boxed()
    }
}

/// The rows of one tree. It stays while another tree of the stage is looked at or read: the rows of
/// each are open and scrolled then as a person left them.
#[derive(Debug, Clone, StatefulView)]
struct TreeList {
    look: Look,
    /// Another window or run is listed anew: its nodes may have the names of this one's.
    #[view(key)]
    stage: ValueKey<Stage>,
    kind: TreeKind,
    /// The tree, or what is said in its place.
    tree: Answer<Arc<str>>,
    listed_nodes: ListedNodes,
    /// The row that shows where the selected node is.
    shown: Option<Handle>,
    /// Whether the tree is of the window a person looks at, which has that row marked. The rows stay
    /// as they are scrolled while it is not.
    is_here: bool,
}

impl PartialEq for TreeList {
    fn eq(&self, other: &Self) -> bool {
        self.look == other.look
            && self.kind == other.kind
            && self.stage == other.stage
            && self.lists_the_same(other)
            && self.shown == other.shown
            && self.is_here == other.is_here
    }
}

impl TreeList {
    fn lists_the_same(&self, other: &Self) -> bool {
        is_same_answer(&self.tree, &other.tree) && self.listed_nodes == other.listed_nodes
    }

    fn outline(&self) -> Rc<Outline> {
        let tree = match &self.tree {
            Ok(tree) => Arc::clone(tree),
            Err(_) => Arc::new(Tree::empty(*self.stage.value())),
        };
        Rc::new(Outline::new(tree, self.listed_nodes))
    }
}

struct TreeListState {
    outline: Rc<Outline>,
    /// Which rows are open. No two trees of a stage share a name, so what was open in one
    /// stays so while another is listed.
    openings: TreeSliverController<Handle>,
    scroll: ScrollController,
    /// How far down each tree of the stage was scrolled when it was listed last.
    left_at: FxHashMap<TreeKind, f64>,
    after_frame: Option<PostFrameHandle>,
}

impl StatefulView for TreeList {
    type State = TreeListState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> TreeListState {
        let state = TreeListState {
            outline: self.outline(),
            openings: TreeSliverController::new(),
            scroll: ScrollController::new(),
            left_at: FxHashMap::default(),
            after_frame: ctx.post_frame_handle(),
        };
        state.show(None, self.shown.as_ref());
        state
    }
}

impl ViewState<TreeList> for TreeListState {
    fn did_update_view(&mut self, old: &TreeList, new: &TreeList) {
        if old.tree.is_ok() {
            self.left_at.insert(old.kind, self.scroll.pixels());
        }
        if !new.lists_the_same(old) {
            self.outline = new.outline();
        }
        if new.tree.is_err() {
            return;
        }
        // A new reading of the same tree leaves the rows where a person scrolled them.
        let is_back = new.kind != old.kind || old.tree.is_err();
        let left_at = is_back.then(|| self.left_at.get(&new.kind).copied().unwrap_or_default());
        if is_back || (new.listed_nodes, &new.shown) != (old.listed_nodes, &old.shown) {
            self.show(left_at, new.shown.as_ref());
        }
    }

    fn build(&self, view: &TreeList, _ctx: &dyn BuildContext) -> impl IntoView {
        let notice: Option<Arc<str>> = match &view.tree {
            Err(why) => Some(Arc::clone(why)),
            Ok(_) if !self.outline.is_empty() => None,
            Ok(_) => Some(match view.kind {
                TreeKind::Widgets => "No widget here was made by the app's own code.".into(),
                TreeKind::Render | TreeKind::Layers | TreeKind::Semantics => {
                    "The tree is empty.".into()
                }
            }),
        };
        let look = view.look.clone();
        let marked = view.shown.clone().filter(|_| view.is_here);
        let outline = Rc::clone(&self.outline);
        let (named, chosen) = (Rc::clone(&self.outline), marked.clone());
        let rows = TreeSliver::new(
            Rc::clone(&self.outline),
            TreeRowExtent::fixed(ROW),
            move |row: &TreeRow<Handle>| {
                let Some(item) = outline.tree().get(&row.node) else {
                    return SizedBox::shrink().boxed();
                };
                NodeRow {
                    look: look.clone(),
                    node: outline.tree().pick(item),
                    name: Name::of(item),
                    chain: outline.chain(&row.node),
                    is_shown: marked.as_ref() == Some(&row.node),
                    marker: row
                        .has_children
                        .then(|| (row.is_expanded, row.controller.clone())),
                }
                .boxed()
            },
        )
        .controller(self.openings.clone())
        .duration(std::time::Duration::ZERO)
        // The row's button keeps the row's text for itself, so its tree item is named here.
        .row_label(move |node| {
            named
                .tree()
                .get(node)
                .map_or_default(|item| Name::of(item).spoken())
        })
        .selected(move |node| chosen.as_ref() == Some(node));
        let rows = Scrollbar::new(
            CustomScrollView::new((FocusableSliver::new(rows).empty_label("Nothing is listed"),))
                .controller(self.scroll.clone()),
        );
        // The rows stay where there are none to see: what is open is kept by what draws them.
        let mut parts = vec![rows.boxed()];
        parts.extend(notice.map(|why| Notice::new(why).boxed()));
        Stack::new(parts).fit(StackFit::Expand)
    }
}

impl TreeListState {
    /// Once the rows are laid out, scrolls them to `left_at`, then opens the way to `node` and
    /// brings its row into view.
    fn show(&self, left_at: Option<f64>, node: Option<&Handle>) {
        if left_at.is_none() && node.is_none() {
            return;
        }
        let Some(after_frame) = self.after_frame.clone() else {
            return;
        };
        let node = node.cloned();
        let outline = Rc::clone(&self.outline);
        let openings = self.openings.clone();
        let scroll = self.scroll.clone();
        // A window that is closing runs no more frames, and has no row to show either.
        let _ = after_frame.clone().schedule(move |_| {
            if let Some(left_at) = left_at {
                scroll_to(&scroll, left_at);
            }
            let Some(node) = node else {
                return;
            };
            let mut has_opened = false;
            for above in outline.on_the_way_to(&node) {
                if openings.is_expanded(&above) == Ok(false) {
                    has_opened |= openings.expand(&above).is_ok();
                }
            }
            let show = move || bring_into_view(&outline, &openings, &scroll, &node);
            if has_opened {
                // The rows just opened have their place once a frame laid them out.
                let _ = after_frame.schedule(move |_| show());
            } else {
                show();
            }
        });
    }
}

/// Scrolls the rows of `outline` until the one of `node` is in the middle, unless it is in view.
fn bring_into_view(
    outline: &Outline,
    openings: &TreeSliverController<Handle>,
    scroll: &ScrollController,
    node: &Handle,
) {
    let is_open = |node: &Handle| openings.is_expanded(node).unwrap_or(true);
    let Some(row) = outline.row_of(node, is_open) else {
        return;
    };
    reveal(scroll, row, ROW);
}

/// What a row says of its node.
#[derive(Debug, Clone, PartialEq)]
struct Name {
    kind: String,
    text: Option<String>,
    is_own: bool,
    is_on_screen: bool,
    omitted_children: u32,
}

impl Name {
    /// The row's name as a reader hears it: the node's kind, and its text where it has one.
    fn spoken(&self) -> String {
        match &self.text {
            Some(text) => format!("{} \"{text}\"", self.kind),
            None => self.kind.clone(),
        }
    }

    fn of(item: &Item) -> Self {
        Self {
            kind: item.kind.clone(),
            text: item.text.clone(),
            is_own: item.is_own,
            is_on_screen: item.shown.is_some_and(|shown| shown.visible.is_some()),
            omitted_children: item.omitted_children,
        }
    }
}

/// One row: a marker that opens it, and the node's name, which selects it.
#[derive(Clone, PartialEq, StatelessView)]
struct NodeRow {
    look: Look,
    node: Pick,
    name: Name,
    chain: Chain,
    /// Whether it is the row that shows where the selected node is.
    is_shown: bool,
    /// Whether its children are shown, and what shows and hides them; `None` where it has none.
    marker: Option<(bool, TreeSliverController<Handle>)>,
}

impl StatelessView for NodeRow {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = &theme.color_scheme;
        let (ground, ink) = if self.is_shown {
            (colors.secondary_container, colors.on_secondary_container)
        } else if self.name.is_own || self.look.tree.get(ctx) != TreeKind::Widgets {
            (Color::TRANSPARENT, colors.on_surface)
        } else {
            (Color::TRANSPARENT, colors.on_surface_variant)
        };
        // A page behind another, a row out of view: there, and not to be seen.
        let faded = |color: Color| {
            if self.name.is_on_screen {
                color
            } else {
                color.with_opacity(0.65)
            }
        };
        let ink = faded(ink);
        let mut name = TextSpan::styled(
            self.name.kind.as_str(),
            TextStyle::new().with_font_size(13.0).with_color(ink),
        );
        if let Some(text) = &self.name.text {
            name = name.with_child(TextSpan::styled(
                format!("  \"{text}\""),
                TextStyle::new().with_color(faded(colors.tertiary)),
            ));
        }
        if self.name.omitted_children > 0 {
            name = name.with_child(TextSpan::styled(
                format!("  {} more not read", self.name.omitted_children),
                TextStyle::new().with_color(colors.error),
            ));
        }
        let drawn = CustomPaint::new().painter(Marker {
            is_open: self.marker.as_ref().map(|(is_open, _)| *is_open),
            chain: self.chain,
            color: colors.on_surface_variant,
            line: colors.outline_variant,
        });
        // As the picture shows it, whichever of the two the pointer is at.
        let is_pointed = self.look.pointed.with(ctx, |pointed| {
            pointed
                .as_ref()
                .is_some_and(|node| node.is_same_node(&self.node))
        });
        let tint = if is_pointed {
            colors.primary.with_opacity(POINTED)
        } else {
            Color::TRANSPARENT
        };
        let marker = SizedBox::new(MARKER, ROW).child(match self.marker.clone() {
            None => drawn.boxed(),
            // For a pointer alone: the row says itself whether it is open, and the arrow keys open it.
            Some((_, openings)) => {
                let node = self.node.handle().clone();
                let toggle = GestureDetector::new().on_tap(move |_ctx| {
                    // Refused once the tree is gone, and its rows with it.
                    let _ = openings.toggle(&node);
                });
                ExcludeSemantics::new().child(toggle.child(drawn)).boxed()
            }
        });
        let select = {
            let (look, node) = (self.look.clone(), self.node.clone());
            move |ctx: &mut EventContext<'_>| look.pick(ctx, Some(node.clone()))
        };
        let enter = {
            let (look, node) = (self.look.clone(), self.node.clone());
            move |ctx: &mut EventContext<'_>, _, _| look.point_at(ctx, Some(node.clone()))
        };
        let leave = {
            let (look, node) = (self.look.clone(), self.node.clone());
            move |ctx: &mut EventContext<'_>, _, _| look.leave(ctx, &node)
        };
        MouseRegion::new().on_enter(enter).on_exit(leave).child(
            ColoredBox::new(ground).child(
                ColoredBox::new(tint).child(
                    Row::new((
                        marker,
                        Expanded::new(
                            RawButton::new(
                                Align::new(Alignment::CENTER_LEFT).child(
                                    Text::rich(name)
                                        .max_lines(1)
                                        .overflow(TextOverflow::Ellipsis),
                                ),
                            )
                            .on_pressed(select),
                        ),
                    ))
                    .cross_axis_alignment(CrossAxisAlignment::Stretch),
                ),
            ),
        )
    }
}

/// What stands before a row's name: the triangle that says whether the row is open, down when it is
/// and to its name when it is not, and the line that joins it to the rows of its chain.
#[derive(Debug, PartialEq)]
pub(super) struct Marker {
    /// `None` where nothing is listed under the row.
    pub(super) is_open: Option<bool>,
    pub(super) chain: Chain,
    pub(super) color: Color,
    pub(super) line: Color,
}

impl CustomPainter for Marker {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let middle = size.center();
        let line = Paint::stroke(self.line, 1.0);
        // Clear of the triangle; the lines of two rows meet at their edge.
        let gap = if self.is_open.is_some() { 6.0 } else { 0.0 };
        if self.chain.above {
            let top = Point::new(middle.x, 0.0);
            let to = Point::new(middle.x, middle.y - gap);
            ctx.canvas().draw_line(top, to, &line);
        }
        if self.chain.below {
            let from = Point::new(middle.x, middle.y + gap);
            let bottom = Point::new(middle.x, size.height);
            ctx.canvas().draw_line(from, bottom, &line);
        }
        let Some(is_open) = self.is_open else {
            return;
        };
        let corners = if is_open {
            [(-4.0, -2.0), (4.0, -2.0), (0.0, 3.0)]
        } else {
            [(-2.0, -4.0), (3.0, 0.0), (-2.0, 4.0)]
        }
        .map(|(x, y)| Point::new(middle.x + x, middle.y + y));
        ctx.canvas()
            .draw_path(&Path::polygon(&corners), &Paint::fill(self.color));
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn std::any::Any).downcast_ref::<Self>() != Some(self)
    }
}
