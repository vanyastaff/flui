//! `same_name` and `covered`: controls a person cannot tell apart, by ear or by touch (ADR-0238 §10).
//!
//! Two controls share a name where they are read one right after the other, with nothing said between
//! them, and have one role, one name and one description: "Delete, button. Delete, button." The words
//! of a row between two of them tell which is which, as WCAG 2.4.4 lets the text around a link do.
//!
//! A control is covered where the controls over it leave no square of it a pointer can press, 24 logical
//! pixels a side (WCAG 2.5.8), or half as wide or high as the control where that is less. It is judged whole
//! where a scroll view shows a part of it, and by what shows elsewhere. A control inside
//! another is over it, since it takes the press they share; of two beside each other a hit test says
//! which. Two that scroll apart are not compared: a button that floats over a list hides a row only until
//! the list is moved. One over the whole surface it is on, as the barrier behind an open menu is, is meant to
//! take every press there, and covers nothing by mistake. A control shown turned does not fill the box the tree
//! gives it, and is not judged. A row a press on itself does nothing to, as one of a tree
//! that is opened and selected by what it holds, is not covered by that.

use std::collections::VecDeque;

use accesskit::Action;
use accesskit_consumer::NodeRef;
use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, Rect};
use flui_protocol::audit::{AuditFinding, AuditRule};
use flui_protocol::tree::{ElementId, ElementRef, Node};

use super::{above, agent_nodes, described, is_target, px, scrolls};
use crate::agent::{
    AgentFilter, Placement, WireReadError, element_id, popup_page_of, shown_bounds, wire_node_in,
};
use crate::owner::SemanticsOwner;

/// The side of the square a pointer has to find free on a control, in logical pixels (WCAG 2.5.8).
const FREE_SIDE: f64 = 24.0;

/// Controls that share no more than this, in logical pixels, stand side by side: an outline drawn over
/// its neighbour's, a rounded sum.
const TOUCHING: f64 = 1.0;

/// How many controls over one are named; the rest are counted.
const NAMED_COVERS: usize = 2;

/// A control a pointer reaches, as `covered` compares it.
struct Control<'a> {
    node: NodeRef<'a>,
    /// Whether a press on itself does something, and not only one on what it holds.
    takes_a_press: bool,
    render: RenderId,
    /// All of it that scrolling brings into view, and what the window shows of it now.
    whole: Rect<f64>,
    shown: Rect<f64>,
    /// The page of the popup it is on.
    page: Option<ElementId>,
    /// The nearest thing above it that scrolls.
    scrolled_by: Option<ElementId>,
}

impl SemanticsOwner {
    /// Every control that reads the same as the control read right before it, in tree order (module docs).
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_same_name(
        &self,
        placement: Placement,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            let mut findings = Vec::new();
            let mut before: Option<Node> = None;
            for (node, clean) in agent_nodes(state, filter) {
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let wire = wire_node_in(&node, id, false, clean);
                if !is_target(&node, &wire) {
                    // A paragraph's words are its description: its role takes no name.
                    if wire.name.is_some() || wire.value.is_some() || wire.description.is_some() {
                        before = None;
                    }
                    continue;
                }
                if let (Some(name), Some(said)) = (&wire.name, &before)
                    && said.name.as_ref() == Some(name)
                    && (said.role, &said.description) == (wire.role, &wire.description)
                {
                    findings.push(AuditFinding::new(
                        AuditRule::SameName,
                        ElementRef::new(placement.window, id),
                        format!(
                            "{} is read right after another of the same name, and nothing says which is which: \
                             name what each acts on, as in \"Delete Milk\", or describe it \
                             (`Semantics::hint`)",
                            described(&node, id)
                        ),
                    ));
                }
                before = Some(wire);
            }
            findings
        })
    }

    /// Every control of which those over it leave no square to press, in tree order (module docs).
    ///
    /// `takes` answers whether a press at a point of the window comes to the first render object and
    /// not to the second, for two that hold neither the other; `level_box`, the whole box of one in the window,
    /// or `None` where it does not fill it.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_covered(
        &self,
        placement: Placement,
        takes: impl Fn(Point<f64>, RenderId, RenderId) -> bool,
        level_box: impl Fn(RenderId) -> Option<Rect<f64>>,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        let ratio = self.device_pixel_ratio();
        self.audit(|state, _| {
            // Whether it fills the window, or the page of the popup it is on.
            let is_barrier = |node: &NodeRef<'_>, shown: Rect<f64>| {
                let surface = popup_page_of(self, node).unwrap_or_else(|| state.root());
                crate::agent::logical_bounds(&surface, ratio).is_some_and(|surface| {
                    shown.width() + TOUCHING >= surface.width()
                        && shown.height() + TOUCHING >= surface.height()
                })
            };
            let controls: Vec<Control<'_>> = agent_nodes(state, filter)
                .filter_map(|(node, clean)| {
                    let id = element_id(&node)?;
                    let wire = wire_node_in(&node, id, false, clean);
                    if !is_target(&node, &wire) || wire.disabled {
                        return None;
                    }
                    let shown =
                        shown_bounds(self, state, &node).filter(|&shown| !is_barrier(&node, shown))?;
                    let render = self.render_object_of(id)?;
                    let level = level_box(render)?;
                    let scroll_view = above(node).find(is_scroll_view);
                    // Of several nodes of one object, the links of a text, each is a part of its box.
                    let is_cut_by_it = |view: &NodeRef<'_>| {
                        let seen = crate::agent::logical_bounds(view, ratio)?.intersect(&level)?;
                        let sides = |at: Rect<f64>| [at.left(), at.top(), at.right(), at.bottom()];
                        let is_near = |(a, b): (f64, f64)| (a - b).abs() <= TOUCHING;
                        sides(seen).into_iter().zip(sides(shown)).all(is_near).then_some(level)
                    };
                    Some(Control {
                        takes_a_press: takes_a_press(&node),
                        node,
                        render,
                        whole: scroll_view.as_ref().and_then(is_cut_by_it).unwrap_or(shown),
                        shown,
                        page: popup_page_of(self, &node).and_then(|page| element_id(&page)),
                        scrolled_by: scroll_view.and_then(|at| element_id(&at)),
                    })
                })
                .collect();
            let mut over: Vec<Vec<usize>> = vec![Vec::new(); controls.len()];
            for (lower, upper) in overlapping(&controls) {
                let (a, b) = (&controls[lower], &controls[upper]);
                if (a.page, a.scrolled_by) != (b.page, b.scrolled_by) {
                    continue;
                }
                let Some(both) = a.shown.intersect(&b.shown) else {
                    continue;
                };
                // The tree order puts what holds a control before it.
                if above(b.node).any(|at| at.id() == a.node.id()) {
                    if a.takes_a_press {
                        over[lower].push(upper);
                    }
                    continue;
                }
                // A third control may lie over some of the points. Two that each take a press the other does
                // not leave each other room.
                let is_over = |one: &Control<'_>, other: &Control<'_>| {
                    points_of(both).any(|at| takes(at, one.render, other.render))
                };
                match (is_over(b, a), is_over(a, b)) {
                    (true, false) => over[lower].push(upper),
                    (false, true) => over[upper].push(lower),
                    _ => {}
                }
            }
            controls
                .iter()
                .zip(over)
                .filter(|(_, over)| !over.is_empty())
                .filter_map(|(control, over)| {
                    let side = |extent: f64| (extent / 2.0).min(FREE_SIDE);
                    let (width, height) =
                        (side(control.whole.width()), side(control.whole.height()));
                    let covers: Vec<Rect<f64>> =
                        over.iter().map(|&at| controls[at].whole).collect();
                    if width <= 0.0
                        || height <= 0.0
                        || has_room(control.whole, &covers, width, height)
                    {
                        return None;
                    }
                    let id = element_id(&control.node)?;
                    let mut named: Vec<String> = over
                        .iter()
                        .take(NAMED_COVERS)
                        .filter_map(|&at| {
                            let node = &controls[at].node;
                            Some(described(node, element_id(node)?))
                        })
                        .collect();
                    if over.len() > NAMED_COVERS {
                        named.push(format!("{} more", over.len() - NAMED_COVERS));
                    }
                    Some(AuditFinding::new(
                        AuditRule::Covered,
                        ElementRef::new(placement.window, id),
                        format!(
                            "{} is {} × {} logical px and lies under {}, which leave no {} × {} px of it to \
                             press: move them apart, or make them one control",
                            described(&control.node, id),
                            px(control.whole.width()),
                            px(control.whole.height()),
                            named.join(" and "),
                            px(width),
                            px(height),
                        ),
                    ))
                })
                .collect()
        })
    }
}

/// The middle of `rect`, and the middles of its quarters.
fn points_of(rect: Rect<f64>) -> impl Iterator<Item = Point<f64>> {
    [
        (0.5, 0.5),
        (0.25, 0.25),
        (0.75, 0.25),
        (0.25, 0.75),
        (0.75, 0.75),
    ]
    .into_iter()
    .map(move |(across, down)| {
        Point::new(
            rect.left() + rect.width() * across,
            rect.top() + rect.height() * down,
        )
    })
}

/// The pairs of `controls` that share more than their edges, the one earlier in the tree first.
fn overlapping(controls: &[Control<'_>]) -> Vec<(usize, usize)> {
    let mut order: Vec<usize> = (0..controls.len()).collect();
    order.sort_by(|&a, &b| controls[a].shown.top().total_cmp(&controls[b].shown.top()));
    let mut pairs = Vec::new();
    let mut open: VecDeque<usize> = VecDeque::new();
    for at in order {
        let rect = controls[at].shown;
        open.retain(|&other| controls[other].shown.bottom() > rect.top() + TOUCHING);
        for &other in &open {
            let beside = controls[other].shown;
            if beside.right().min(rect.right()) - beside.left().max(rect.left()) > TOUCHING
                && beside.bottom().min(rect.bottom()) - rect.top() > TOUCHING
            {
                pairs.push((at.min(other), at.max(other)));
            }
        }
        open.push_back(at);
    }
    pairs.sort_unstable();
    pairs
}

/// Whether `rect` has a free `width` × `height` beside `covers`. A free place can be moved left until it
/// meets the edge of `rect` or of a cover, so those are the only places looked at.
fn has_room(rect: Rect<f64>, covers: &[Rect<f64>], width: f64, height: f64) -> bool {
    std::iter::once(rect.left())
        .chain(covers.iter().map(Rect::right))
        .filter(|&left| left >= rect.left() && left + width <= rect.right())
        .any(|left| {
            let mut across: Vec<(f64, f64)> = covers
                .iter()
                .filter(|cover| cover.left() < left + width && cover.right() > left)
                .map(|cover| (cover.top(), cover.bottom()))
                .collect();
            across.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut free_from = rect.top();
            for (top, bottom) in across {
                if top - free_from >= height {
                    return true;
                }
                free_from = free_from.max(bottom);
            }
            rect.bottom() - free_from >= height
        })
}

/// Whether a press on `node` itself does something. A row that is open and selected, as those of a tree are,
/// only says so: its actions are for a person who presses nothing.
fn takes_a_press(node: &NodeRef<'_>) -> bool {
    [Action::Click, Action::SetValue]
        .into_iter()
        .any(|action| node.data().supports_action(action))
}

/// Whether `node` scrolls what is in it: it publishes a scroll, or its position is the slider's in it.
fn is_scroll_view(node: &NodeRef<'_>) -> bool {
    scrolls(node) || node.role() == accesskit::Role::ScrollView
}
