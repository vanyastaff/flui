//! `no_alternative`: a gesture nothing else does the same as (ADR-0596 §2).
//!
//! WCAG 2.2 asks that what a path or several fingers do can be done with one press (2.5.1), that a drag has a way
//! without one (2.5.7), and that all of it works from the keyboard (2.1.1). An action of an element is that way:
//! assistive technology offers it, a switch and a voice reach it, and an agent calls it.
//!
//! A gesture is answered by its kind, on the way from the element it is made on to the root. The tree says which
//! action there is and not what it does: a drag on a slider that does something other than set its value passes.
//!
//! | Gesture | Answered by |
//! |---------|-------------|
//! | a drag along an axis | a scroll action along that axis, `increment` or `decrement`, a value or a selection to set, `expand` or `collapse`, a command |
//! | several fingers | `increment` or `decrement`, a value to set, a command |
//! | a double tap | `increment` or `decrement`, a selection to set, a command |
//! | a long press, a secondary tap, a force press | a context menu, a command; a selection to set for a long press |
//!
//! A press of the element answers none: a tap and a double tap of one control are two operations. A row swiped to
//! the side in a list that scrolls down is what the rule is for, so a scroll answers along its axis alone, and the
//! slider that stands for its position answers nothing. What stands around a scroll view, a dialog or a popup says
//! nothing of a gesture inside it but where that is a scroll.

use accesskit::{Action, HasPopup, Role};
use accesskit_consumer::NodeRef;
use flui_foundation::PointerGestures;
use flui_foundation::geometry::Size;
use flui_protocol::audit::{AuditFinding, AuditRule};
use flui_protocol::tree::{ElementId, ElementRef};

use super::{described, px, read_node_at, stands_for_a_scroll};
use crate::agent::{AgentFilter, Placement, WireReadError, element_id, is_popup_page};
use crate::owner::SemanticsOwner;

/// The gestures a detector takes, and the element it takes them on.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "what the rule reads of a detector, given whole by its one caller"
)]
pub struct GestureClaim {
    /// The element the detector holds, or is on, or stands in.
    pub element: ElementId,
    /// Whether the detector holds the element: what disables that one leaves the detector be.
    pub is_held: bool,
    /// What it takes.
    pub gestures: PointerGestures,
    /// How much of it the window shows.
    pub shown: Size,
}

impl SemanticsOwner {
    /// Every claim of `claims` with a gesture nothing else does the same as (module docs), in their order. One on a
    /// disabled element, or under one, is passed over, and so is one `is_reached`, given its place in `claims`,
    /// says no pointer comes to; it is asked for those alone that would be findings.
    ///
    /// # Errors
    ///
    /// As [`Self::audit_unnamed`].
    pub fn audit_no_alternative(
        &self,
        placement: Placement,
        claims: &[GestureClaim],
        is_reached: impl Fn(usize) -> bool,
    ) -> Result<Vec<AuditFinding>, WireReadError> {
        let filter = AgentFilter::of(self);
        self.audit(|state, _| {
            let mut findings = Vec::new();
            for (nth, claim) in claims.iter().enumerate() {
                let Some(node) = read_node_at(state, filter, claim.element) else {
                    continue;
                };
                let Some(id) = element_id(&node) else {
                    continue;
                };
                let left = unanswered(self, node, *claim);
                if left.is_empty() || !is_reached(nth) {
                    continue;
                }
                findings.push(AuditFinding::new(
                    AuditRule::NoAlternative,
                    ElementRef::new(placement.window, id),
                    format!(
                        "{} takes a {left} over {} × {} logical px, and no action of it or around it does the \
                         same: offer what it does as one (`Semantics::on_increment`, `Semantics::custom_action`), \
                         put it in a `GestureAlternatives`, say what else on the \
                         screen does it (`gestures_offered_by`), or why only the gesture can \
                         (`essential_gestures`)",
                        described(&node, id),
                        px(claim.shown.width),
                        px(claim.shown.height),
                    ),
                ));
            }
            findings
        })
    }
}

/// Those of `gestures`, taken on `node`, that no action of it or around it answers; none on what is disabled.
fn unanswered(owner: &SemanticsOwner, node: NodeRef<'_>, claim: GestureClaim) -> PointerGestures {
    let mut left = claim.gestures;
    let mut is_inside = false;
    // What is read may stand above what is held.
    let is_held = claim.is_held && element_id(&node) == Some(claim.element);
    for at in std::iter::successors(Some(node), NodeRef::parent) {
        if at.is_disabled() && !(is_held && at.id() == node.id()) {
            return PointerGestures::NONE;
        }
        let scrolled = scrolled_by(&at);
        left = left.without(scrolled);
        if !is_inside {
            left = left.without(answered_by(&at));
        }
        is_inside |= at.role() == Role::ScrollView
            || !scrolled.is_empty()
            || matches!(at.role(), Role::Dialog | Role::AlertDialog)
            || is_popup_page(owner, &at);
    }
    left
}

/// The drags the scroll actions of `node` do the same as.
fn scrolled_by(node: &NodeRef<'_>) -> PointerGestures {
    let data = node.data();
    let offers = |one, other| data.supports_action(one) || data.supports_action(other);
    let mut drags = PointerGestures::NONE;
    let is_view = node.role() == Role::ScrollView;
    let is_along = |ends: [Option<f64>; 3]| is_view && ends.iter().any(Option::is_some);
    if offers(Action::ScrollLeft, Action::ScrollRight)
        || is_along([data.scroll_x(), data.scroll_x_min(), data.scroll_x_max()])
    {
        drags |= PointerGestures::DRAG_X;
    }
    if offers(Action::ScrollUp, Action::ScrollDown)
        || is_along([data.scroll_y(), data.scroll_y_min(), data.scroll_y_max()])
    {
        drags |= PointerGestures::DRAG_Y;
    }
    drags
}

/// The gestures the actions of `node`, its scrolls aside, are another way for (module docs).
fn answered_by(node: &NodeRef<'_>) -> PointerGestures {
    if node.role() == Role::Slider && stands_for_a_scroll(node) {
        return PointerGestures::NONE;
    }
    let data = node.data();
    let offers = |actions: &[Action]| actions.iter().any(|&action| data.supports_action(action));
    let holds =
        PointerGestures::LONG_PRESS | PointerGestures::SECONDARY_TAP | PointerGestures::FORCE_PRESS;
    let mut answered = PointerGestures::NONE;
    if data.supports_action(Action::CustomAction) && !data.custom_actions().is_empty() {
        return PointerGestures::DRAG
            | PointerGestures::MULTIPOINT
            | PointerGestures::DOUBLE_TAP
            | holds;
    }
    if offers(&[Action::Increment, Action::Decrement]) {
        answered |=
            PointerGestures::DRAG | PointerGestures::MULTIPOINT | PointerGestures::DOUBLE_TAP;
    }
    if offers(&[Action::SetValue]) && !node.is_read_only() {
        answered |= PointerGestures::DRAG | PointerGestures::MULTIPOINT;
    }
    if offers(&[Action::SetTextSelection]) {
        answered |=
            PointerGestures::DRAG | PointerGestures::DOUBLE_TAP | PointerGestures::LONG_PRESS;
    }
    if offers(&[Action::Expand, Action::Collapse]) {
        answered |= PointerGestures::DRAG;
    }
    if offers(&[Action::ShowContextMenu]) || data.has_popup() == Some(HasPopup::Menu) {
        answered |= holds;
    }
    answered
}
