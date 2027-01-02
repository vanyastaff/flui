//! Accessibility rules over the published semantics tree (ADR-0400 §5, ADR-0238 §10).
//!
//! Each rule reads the tree an agent reads, the AccessKit tree the platform
//! adapter is handed, and answers the elements that break it as the protocol's
//! [`AuditFinding`]s. The development agent's `audit.screen` is their caller. The
//! testing kit's gesture-alternatives check shares only [`MinimumTarget::admits`],
//! against a minimum of its own (`flui-testing`'s `gesture_alternatives`).
//!
//! - [`SemanticsOwner::audit_unnamed`]: an interactive element with no
//!   accessible name.
//! - [`SemanticsOwner::audit_target_size`]: an interactive element of which a pointer
//!   reaches less than the minimum target once it is scrolled into view.
//! - [`SemanticsOwner::audit_unreachable`]: an interactive element with no size, or outside the
//!   window with nothing to scroll it in.
//! - [`SemanticsOwner::audit_no_keyboard`]: an interactive element that takes no focus and has no
//!   keys elsewhere.
//! - [`SemanticsOwner::audit_no_alternative`]: a gesture no action does the same as (`gestures`).
//! - [`SemanticsOwner::audit_same_name`] and [`SemanticsOwner::audit_covered`]: controls a person cannot
//!   tell apart by ear, or press apart (`crowding`).
//! - [`SemanticsOwner::audit_focus_order`]: a step of Tab back to what is read earlier.
//!
//! An element is interactive when it advertises an action that operates it
//! (`invoke`, `toggle`, `set_value`, `select`, `expand`, `collapse`); focus and
//! reveal alone move the cursor or the viewport, not the control. A context
//! menu (`show_context_menu`) does not make an element interactive either: a
//! `SelectionArea` offers one on the text region it covers, which is no
//! control, and the action reads the same as a long press a `GestureDetector`
//! offers. Counting it would judge a short line of selectable text as a target,
//! and let a window-sized selection region admit every small control inside it
//! as a target inside a larger one. Flutter 3.50.1's tap-target guidelines
//! count an authored long press; an element operated by a long press alone is
//! not judged here.
//!
//! The size of a target is what a pointer reaches of it once every scrollable
//! above it has revealed as much of it as it can, never what the window shows
//! of it now (ADR-0400 §5). Which edge moves with a scroll position and which
//! stays is known where the clips are, so the caller answers it
//! (`PipelineOwner::revealed_size` in `flui-rendering`); the published bounds
//! are already narrowed to what shows. Judging the part a scrollable shows is
//! the defect Flutter's tracker records for its `MinimumTapTargetGuideline`,
//! which fails a row partly scrolled under a pinned app bar
//! (flutter/flutter#144121). An element that nothing shows now, neither the window
//! nor the popup it is on, is not judged.
//!
//! The slider that stands for a scroll view's position is no target: it covers
//! the whole view, assistive technology sets its value, and a pointer in it
//! reaches the content. It is neither judged nor what a missed target lands on.
//! It publishes a scroll, or, in a view that loops and has no end, is the child of a scroll view.
//!
//! The keyboard operates an element that takes the focus. One that does not is spared where it
//! publishes the keys that do the same (`keyboard_shortcut`, the web's `aria-keyshortcuts`), as a
//! dialog's barrier names Escape, and under an element that publishes both a menu (`has_popup`) and
//! the keys that open it: the toolbar of a text selection leaves the focus in the text, whose menu
//! key opens the same commands. Any other key above an element says nothing of it. A disabled
//! element is spared too, and a tab, an option or a check box that has no handler. A menu is
//! published by an element without a role or of one ARIA gives `aria-haspopup`, which a toolbar is
//! not: the element that names the key stands around it. WCAG 2.1.1 asks for
//! a way to operate by keys, not for a stop of Tab.
//!
//! A step of Tab goes back where the element it lands on is read before the one it leaves (ADR-0575).
//! The step out to an element that holds the one it leaves is none, nor one inside a selectable
//! document, whose texts are read by where they are laid out.
//!
//! Two kinds of target are not judged, from what the tree publishes:
//!
//! - an inline link: a `link` beside text in the same parent (the regions a
//!   paragraph publishes for its spans), whose height the line sets. WCAG 2.5.8
//!   exempts a target in a sentence or constrained by the line-height of
//!   non-target text; a link alone in its parent is judged.
//! - a target inside an interactive ancestor whose own hit region meets the
//!   minimum: a pointer that misses the small target lands on that ancestor.
//!   Android's Accessibility Test Framework demotes this case to a warning
//!   ("clickable ancestor"); an [`AuditFinding`] has no severity to say so
//!   (`docs/gaps.md`, ADR-0400), so the case is not judged rather than reported
//!   as a defect.
//!
//! A target an ancestor's fixed clip cuts stays judged by what the clip leaves,
//! and its finding names the bounds it was cut from: a pointer reaches only the
//! part shown, and nothing else catches the miss. That is the framework's
//! "clipped by ancestor" case, which it also reports, as a warning.

mod crowding;
mod gestures;

pub use gestures::GestureClaim;

use accesskit::{NodeId, TreeId};
use accesskit_consumer::{FilterResult, NodeRef, TreeState};
use flui_foundation::geometry::{Rect, Size};
use flui_foundation::{FocusNodeId, RenderId};
use flui_protocol::{
    audit::AuditFinding, audit::AuditRule, tree::ElementId, tree::ElementRef, tree::Node,
    tree::WindowId, wire::ActionName, wire::Role,
};
use rustc_hash::FxHashMap;

use crate::agent::{
    AgentFilter, NoTreeReason, Placement, WireReadError, element_id, popup_page_of, shown_bounds,
    wire_node, wire_node_in,
};
use crate::owner::SemanticsOwner;

/// The smallest hit region, in logical pixels on each axis, a pointer is
/// expected to reach: what [`SemanticsOwner::audit_target_size`] judges against.
///
/// The minimum belongs to the gesture settings of the presentation
/// (`GestureSettings::min_target` in `flui-interaction`, per pointer kind), so
/// the caller picks it for the pointer it judges for and passes it in: this
/// crate sits below the one that owns it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinimumTarget(f64);

impl MinimumTarget {
    /// A minimum of `extent` logical pixels on each axis; `None` unless it is
    /// finite and positive.
    #[must_use]
    pub fn try_new(extent: f64) -> Option<Self> {
        (extent.is_finite() && extent > 0.0).then_some(Self(extent))
    }

    /// The extent, in logical pixels.
    #[must_use]
    pub const fn get(self) -> f64 {
        self.0
    }

    /// Whether a region `width` × `height` logical pixels meets the minimum on
    /// both axes, to within half a hundredth of a logical pixel, which absorbs
    /// the round-off of summed edges and of the round trip to device pixels a published extent
    /// takes. A non-finite extent, infinite or NaN, does not.
    #[must_use]
    pub fn admits(self, width: f64, height: f64) -> bool {
        let meets = |extent: f64| extent.is_finite() && extent + ADMIT_TOLERANCE >= self.0;
        meets(width) && meets(height)
    }
}

/// How far, in logical pixels, an extent may fall short of a
/// [`MinimumTarget`] and still meet it.
///
/// `target_size` measures logical rects, whose edges are sums down the tree. The testing kit's
/// gesture-alternatives check reads a published extent, scaled to device pixels and back, and
/// at a ratio that is not a power of two the round trip leaves an extent laid
/// out at exactly the minimum a few ulps under it (a 44 px target from 7 px to
/// 51 px: `51 × 1.3 / 1.3 - 7 × 1.3 / 1.3` is `43.999999999999993` in `f64`).
/// Flutter's `MinimumTapTargetGuideline` allows `1e-10`, which the round-off of
/// edges past about 10⁶ px exceeds (there the same round trip misses by up to
/// about `2.3e-10`). Half a
/// hundredth of a pixel is far above any round-off, and a fiftieth of the
/// smallest device pixel a platform draws (at a ratio of 4), so no target a
/// device draws smaller passes; and a target that fails prints, at a finding's
/// two decimals, under the minimum it fails.
const ADMIT_TOLERANCE: f64 = 0.005;

impl SemanticsOwner {
    /// Every interactive element of the published tree with no accessible
    /// name, in tree order (module docs).
    ///
    /// Elements past a scroll view's edge count: they are elements of the
    /// interface a reader moves to, shown or not. A hidden subtree does not.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly,
    /// [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn audit_unnamed(&self, placement: Placement) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            let mut findings = Vec::new();
            for (node, clean) in agent_nodes(state, filter) {
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let wire = wire_node_in(&node, id, false, clean);
                if !is_interactive(&wire.actions) || wire.name.is_some() {
                    continue;
                }
                findings.push(AuditFinding::new(
                    AuditRule::Unnamed,
                    ElementRef::new(placement.window, id),
                    format!(
                        "this {} has no accessible name: give it a label, or a text a reader \
                         can speak",
                        role_name(wire.role)
                    ),
                ));
            }
            findings
        })
    }

    /// Every interactive element the window or a popup shows of which a pointer reaches
    /// less than `minimum` on either axis, in tree order (module docs).
    ///
    /// `revealed` answers how much of a rect in the window's coordinates, which
    /// this render object or a region of it takes up, a pointer reaches once it
    /// is scrolled into view: `PipelineOwner::revealed_size` in
    /// `flui-rendering`. What it answers `None` for is not judged.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_target_size(
        &self,
        minimum: MinimumTarget,
        placement: Placement,
        revealed: impl Fn(RenderId, Rect<f64>) -> Option<Size>,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        // The size `element` was laid out with, and what a pointer reaches of it.
        let reached = |element: ElementId| {
            let bounds = self.tree().window_reveal_rect(self.node_of(element)?)?;
            let reached = revealed(self.render_object_of(element)?, bounds)?;
            Some((bounds.size(), reached))
        };
        let admitted = |element: ElementId| {
            reached(element).is_some_and(|(_, size)| minimum.admits(size.width, size.height))
        };
        self.audit(|state, _| {
            let mut findings = Vec::new();
            for (node, clean) in agent_nodes(state, filter) {
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let wire = wire_node_in(&node, id, false, clean);
                if !is_target(&node, &wire) {
                    continue;
                }
                // Nothing shows it, and it is not judged.
                if shown_bounds(self, state, &node).is_none() {
                    continue;
                }
                // One laid out with no size is what `audit_unreachable` finds.
                let Some((bounds, Size { width, height })) =
                    reached(id).filter(|(bounds, _)| !bounds.is_empty())
                else {
                    continue;
                };
                if minimum.admits(width, height)
                    || is_inline_link(&node, wire.role, filter)
                    || is_in_a_larger_target(&node, admitted)
                {
                    continue;
                }
                let is_cut = (bounds.width - width).abs() > CLIP_EPSILON
                    || (bounds.height - height).abs() > CLIP_EPSILON;
                let drawn = if is_cut {
                    format!(
                        ", clipped from its {} × {} bounds",
                        px(bounds.width),
                        px(bounds.height)
                    )
                } else {
                    String::new()
                };
                findings.push(AuditFinding::new(
                    AuditRule::TargetSize,
                    ElementRef::new(placement.window, id),
                    format!(
                        "this {}'s hit region is {} × {} logical px{drawn}, under the \
                         platform's {} px minimum target",
                        role_name(wire.role),
                        px(width),
                        px(height),
                        px(minimum.get())
                    ),
                ));
            }
            findings
        })
    }

    /// Every interactive element nothing can point at, in tree order: it was laid out with no
    /// size, or lies wholly outside the window, or the page of the popup it is on, with no scrollable
    /// above it there.
    ///
    /// Three kinds are not judged, since the tree does not say that they are lost. One with a
    /// scrollable above it: scrolling may reveal it. A scrollable itself, whose size is that of a
    /// panel, closed or open, while what is to be reached is its content. And one a clip hides
    /// whole, which the assembly publishes as hidden and an agent does not read: screens park a
    /// closed drawer or the next page there on purpose.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_unreachable(
        &self,
        placement: Placement,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        let published_ratio = self.device_pixel_ratio();
        self.audit(|state, _| {
            let mut findings = Vec::new();
            for (node, clean) in agent_nodes(state, filter) {
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let wire = wire_node_in(&node, id, false, clean);
                if !is_interactive(&wire.actions) || scrolls(&node) {
                    continue;
                }
                let bounds = crate::agent::logical_bounds(&node, published_ratio)
                    .filter(|bounds| !bounds.is_empty());
                let page = popup_page_of(self, &node);
                let surface = page.unwrap_or_else(|| state.root());
                let detail = match (
                    bounds,
                    crate::agent::logical_bounds(&surface, published_ratio),
                ) {
                    (None, _) => format!(
                        "this {} was laid out with no size, so no pointer can reach it",
                        role_name(wire.role)
                    ),
                    (Some(bounds), Some(surface))
                        if surface
                            .intersect(&bounds)
                            .is_none_or(|seen| seen.is_empty())
                            && !std::iter::successors(Some(node), |at| {
                                let ends = page.is_some_and(|page| page.id() == at.id());
                                at.parent().filter(|_| !ends)
                            })
                            .skip(1)
                            .any(|above| scrolls(&above)) =>
                    {
                        format!(
                            "this {}, {} × {} logical px at ({}, {}), stands outside the {}, \
                             and nothing scrolls it into view",
                            role_name(wire.role),
                            px(bounds.width()),
                            px(bounds.height()),
                            px(bounds.left()),
                            px(bounds.top()),
                            if page.is_some() {
                                "popup it is on"
                            } else {
                                "window"
                            },
                        )
                    }
                    _ => continue,
                };
                findings.push(AuditFinding::new(
                    AuditRule::Unreachable,
                    ElementRef::new(placement.window, id),
                    detail,
                ));
            }
            findings
        })
    }

    /// Every interactive element the keyboard does not operate, in tree order: it takes no focus,
    /// and nothing publishes the keys that do the same (module docs).
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_no_keyboard(
        &self,
        placement: Placement,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            let mut findings = Vec::new();
            for (node, clean) in agent_nodes(state, filter) {
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let wire = wire_node_in(&node, id, false, clean);
                if !is_target(&node, &wire)
                    || wire.focusable
                    || wire.disabled
                    || has_keys_elsewhere(&node)
                    || is_inert(&node, &wire)
                {
                    continue;
                }
                findings.push(AuditFinding::new(
                    AuditRule::NoKeyboard,
                    ElementRef::new(placement.window, id),
                    format!(
                        "this {} takes no focus, so no key does what a pointer does here: use a `RawButton` or \
                         a `Focus` with actions, or name the keys (`Semantics::keyboard_shortcut`)",
                        role_name(wire.role)
                    ),
                ));
            }
            findings
        })
    }

    /// The controls that are pressed (buttons, tabs, menu items, links, whatever `invoke`, `toggle`,
    /// `select`, `expand` or `collapse` operates), in tree order: each as an agent names it, and the render object that is
    /// it. A field a person writes in, a slider, a control that is off (it publishes no such action) and a
    /// link that is a part of a text are none.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn pressed_controls(
        &self,
        window: WindowId,
    ) -> Result<Vec<(ElementRef, RenderId)>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            agent_nodes(state, filter)
                .filter_map(|(node, clean)| {
                    let id = element_id(&node)?;
                    let wire = wire_node_in(&node, id, false, clean);
                    let is_pressed =
                        is_target(&node, &wire) && !wire.actions.contains(&ActionName::SetValue);
                    let source = self.tree().get(self.node_of(id)?)?.source_render_id()?;
                    is_pressed.then_some((ElementRef::new(window, id), source))
                })
                .collect()
        })
    }

    /// Every step of `traversal`, the nodes Tab visits in its order, that goes back in the reading
    /// order: the element it lands on is read before the one it leaves (module docs). A node no
    /// element stands for is passed over.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_focus_order(
        &self,
        placement: Placement,
        traversal: &[FocusNodeId],
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            let mut read = FxHashMap::default();
            for (place, (node, _)) in agent_nodes(state, filter).enumerate() {
                if let Some(focus) = element_id(&node).and_then(|id| self.focus_node_of(id)) {
                    read.entry(focus).or_insert((place, node));
                }
            }
            let stops: Vec<_> = traversal
                .iter()
                .filter_map(|focus| read.get(focus))
                .collect();
            stops
                .windows(2)
                .filter_map(|step| {
                    let &[&(from_place, from), &(to_place, to)] = step else {
                        return None;
                    };
                    // What holds the element it leaves is read before it and stands around it.
                    let holds = above(from).any(|above| above.id() == to.id());
                    if to_place > from_place || holds {
                        return None;
                    }
                    // A selectable document reads its texts by where they are laid out, and Tab
                    // visits what is in it as it is declared (ADR-0575).
                    let around = above(from).find(|a| above(to).any(|b| a.id() == b.id()))?;
                    if element_id(&around).is_some_and(|id| self.reads_as_laid_out(id)) {
                        return None;
                    }
                    let id = element_id(&to)?;
                    Some(AuditFinding::new(
                        AuditRule::FocusOrder,
                        ElementRef::new(placement.window, id),
                        format!(
                            "Tab comes to {} after {}, which is read later: put the widgets in the order \
                             they are shown in, or give one a `Semantics::reading_rank`",
                            described(&to, id),
                            described(&from, element_id(&from)?),
                        ),
                    ))
                })
                .collect()
        })
    }

    /// Whether the children of `element` are read by where they are laid out.
    fn reads_as_laid_out(&self, element: ElementId) -> bool {
        self.node_of(element)
            .and_then(|id| self.tree().get(id))
            .is_some_and(|node| node.config().makes_document_selections())
    }

    /// The node of the focus tree `element` stands for.
    fn focus_node_of(&self, element: ElementId) -> Option<FocusNodeId> {
        self.tree()
            .get(self.node_of(element)?)?
            .config()
            .focus_node()
    }

    /// `element` when an agent reads it, else the nearest element above it that one does: a node a
    /// clip hides and a plain container are in the published tree and in no agent's snapshot.
    /// `None` when the tree holds no such element.
    #[must_use]
    pub fn read_element_at(&self, element: ElementId) -> Option<ElementId> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| element_id(&read_node_at(state, filter, element)?))
            .ok()
            .flatten()
    }

    /// Runs `rule` over the published tree.
    fn audit<R>(&self, rule: impl FnOnce(&TreeState, bool) -> R) -> Result<R, WireReadError> {
        self.with_published(rule)
            .map_err(|no_tree_reason| match no_tree_reason {
                NoTreeReason::NoTree => WireReadError::NoTree,
                NoTreeReason::Malformed => WireReadError::Malformed,
            })
    }
}

/// The node of `element` when an agent reads it, else of the nearest above it that one does.
fn read_node_at(state: &TreeState, filter: AgentFilter, element: ElementId) -> Option<NodeRef<'_>> {
    let node = state.node_by_tree_local_id(NodeId(element.as_u64()), TreeId::ROOT)?;
    std::iter::successors(Some(node), NodeRef::parent)
        .find(|node| filter.apply(node) == FilterResult::Include)
}

/// Bounds closer than this, in logical pixels, are the same: a region this
/// close to its bounds is not reported as clipped.
const CLIP_EPSILON: f64 = 1e-3;

/// Whether `node` scrolls its children: it publishes a scroll position or extent.
fn scrolls(node: &NodeRef<'_>) -> bool {
    let data = node.data();
    [
        data.scroll_x(),
        data.scroll_x_min(),
        data.scroll_x_max(),
        data.scroll_y(),
        data.scroll_y_min(),
        data.scroll_y_max(),
    ]
    .iter()
    .any(Option::is_some)
}

/// Whether `node`, a slider, stands for a scroll view's position. That of a view that loops has no end
/// to publish, so it is told by the view it is in: a slider an application puts straight under a role
/// `ScrollView` of its own is taken for one.
fn stands_for_a_scroll(node: &NodeRef<'_>) -> bool {
    scrolls(node)
        || node
            .parent()
            .is_some_and(|above| above.role() == accesskit::Role::ScrollView)
}

/// Whether `node`, of `role`, is a link set inline in text (module docs): a
/// `link` with a sibling the agent reads that has a name and operates nothing.
fn is_inline_link(node: &NodeRef<'_>, role: Role, filter: AgentFilter) -> bool {
    if role != Role::Link {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    parent
        .filtered_children(|child| filter.apply(child))
        .filter(|sibling| sibling.id() != node.id())
        .any(|sibling| {
            element_id(&sibling).is_some_and(|id| {
                let wire = wire_node(&sibling, id, false);
                wire.name.is_some() && !is_interactive(&wire.actions)
            })
        })
}

/// Whether `node` is inside a target that is `admitted` (module docs).
fn is_in_a_larger_target(node: &NodeRef<'_>, admitted: impl Fn(ElementId) -> bool) -> bool {
    std::iter::successors(node.parent(), NodeRef::parent).any(|above| {
        element_id(&above)
            .is_some_and(|id| is_target(&above, &wire_node(&above, id, false)) && admitted(id))
    })
}

/// Whether `node` publishes the keys that do what a pointer does here, or is under a node that
/// publishes those that open its commands as a menu (module docs).
fn has_keys_elsewhere(node: &NodeRef<'_>) -> bool {
    let has_keys = |at: &NodeRef<'_>| {
        at.data()
            .keyboard_shortcut()
            .is_some_and(|keys| !keys.trim().is_empty())
    };
    has_keys(node)
        || std::iter::successors(node.parent(), NodeRef::parent).any(|above| {
            above.data().has_popup() == Some(accesskit::HasPopup::Menu) && has_keys(&above)
        })
}

/// Whether `node`, which reads as `wire`, lists nothing but a selection or a mark it has no handler
/// for: UI Automation offers them by the role and the state alone.
fn is_inert(node: &NodeRef<'_>, wire: &Node) -> bool {
    !node.data().supports_action(accesskit::Action::Click)
        && wire.actions.iter().all(|action| {
            matches!(action, ActionName::Select | ActionName::Toggle) || !is_interactive(&[*action])
        })
}

/// Whether a pointer operates `node`, which reads as `wire`: an interactive element but the slider
/// that stands for a scroll view's position (module docs).
fn is_target(node: &NodeRef<'_>, wire: &Node) -> bool {
    is_interactive(&wire.actions) && !(wire.role == Role::Slider && stands_for_a_scroll(node))
}

/// Whether `actions` include one that operates the control (module docs).
fn is_interactive(actions: &[ActionName]) -> bool {
    actions.iter().any(|action| {
        matches!(
            action,
            ActionName::Invoke
                | ActionName::Toggle
                | ActionName::SetValue
                | ActionName::Select
                | ActionName::Expand
                | ActionName::Collapse
        )
    })
}

/// Every node an agent reads, in tree order (the root first, then each
/// child's subtree before its next sibling), paired with whether neither it
/// nor any ancestor carries `data().is_hidden()`. The walk keeps its own
/// stack, so a deep tree does not grow the thread's, and visits each node once.
fn agent_nodes(
    state: &TreeState,
    filter: AgentFilter,
) -> impl Iterator<Item = (NodeRef<'_>, bool)> {
    let root = state.root();
    let mut pending = vec![(root, !root.data().is_hidden())];
    std::iter::from_fn(move || {
        let (node, clean) = pending.pop()?;
        let start = pending.len();
        pending.extend(
            node.filtered_children(|child| filter.apply_in(child, clean))
                .map(|child| (child, clean && !child.data().is_hidden())),
        );
        pending[start..].reverse();
        Some((node, clean))
    })
}

/// How a finding names a role, for people: its wire name in words. Every role
/// has a wire name, `unknown` included.
fn role_name(role: Role) -> String {
    role.name().replace('_', " ")
}

/// `value` logical pixels as a finding prints them: at most two decimals.
fn px(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    format!("{rounded}")
}

/// The nodes that hold `node`, the nearest first.
fn above(node: NodeRef<'_>) -> impl Iterator<Item = NodeRef<'_>> {
    std::iter::successors(node.parent(), NodeRef::parent)
}

/// `node`, the element `id`, as a finding names it: its role, and its name where it has one.
fn described(node: &NodeRef<'_>, id: ElementId) -> String {
    let wire = wire_node(node, id, false);
    match wire.name.as_deref().filter(|name| !name.is_empty()) {
        Some(name) => {
            let quoted: String = name.chars().take(QUOTED_CHARS).collect();
            format!("the {} \"{quoted}\"", role_name(wire.role))
        }
        None => format!("a {}", role_name(wire.role)),
    }
}

/// How many characters of a name a finding quotes.
const QUOTED_CHARS: usize = 40;
