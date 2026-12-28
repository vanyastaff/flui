//! Whether a press in a field is one that a widget at a placeholder takes.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerButton, PointerEvent, PointerEventExt, PointerKind};
use flui_interaction::pointer::{HitTestResult, PointerDispatch, PressProbe};
use flui_objects::SubtreeAnchor;
use flui_rendering::pipeline::PipelineCell;

use crate::surface_point::surface_point_in_root;

/// Asks the widgets at a mounted field's placeholders whether they take a press.
///
/// A press one of them takes (a chip's button, a field inside a chip) is that widget's: the field's
/// own taps, double tap and long press stay out of its contest, so the widget's tap runs when the
/// press ends and a quick second one runs too. A press none of them takes, on a chip that is a label,
/// is the field's.
#[derive(Clone)]
pub(super) struct PlaceholderPress {
    pub(super) pipeline: Option<PipelineCell>,
    /// Holds the editable, whose children are the placeholders' widgets.
    pub(super) inner_anchor: SubtreeAnchor,
    pub(super) probe: Rc<RefCell<Option<PressProbe>>>,
}

impl PlaceholderPress {
    /// Whether the field's own recognizers may take the contact `dispatch` begins: they may unless
    /// it is a primary press that a widget at a placeholder takes. A secondary press opens the
    /// field's menu there as over the words.
    pub(super) fn is_the_fields(&self, dispatch: PointerDispatch<'_>) -> bool {
        let PointerEvent::Down(press) = dispatch.global else {
            return true;
        };
        if press.button() != PointerButton::PRIMARY {
            return true;
        }
        let pressed = self
            .pipeline
            .as_ref()
            .zip(dispatch.global.position())
            .and_then(|(owner, at)| surface_point_in_root(owner, &self.inner_anchor, at));
        pressed.is_none_or(|at| !self.takes(at, press.pointer.kind))
    }

    /// Whether a widget at a placeholder takes a primary press of a `kind` contact at `at`, in the
    /// render root's coordinates, as its recognizers would answer the press itself. False while
    /// the field is not laid out or a frame phase holds the tree.
    ///
    /// Hit tests and recognizers' admissions are application code: the hit test runs under the
    /// pipeline's borrow, which resumes a panic once the path is complete, and the recognizers are
    /// asked after it.
    pub(super) fn takes(&self, at: Offset<f64>, kind: PointerKind) -> bool {
        let (Some(pipeline), Some(anchor)) = (&self.pipeline, self.inner_anchor.get()) else {
            return false;
        };
        // The path outlives the borrow, and so do the payloads its entries drop.
        let mut path = HitTestResult::new();
        let local = pipeline
            .try_with_layout(|owner| {
                let tree = owner.render_tree();
                let editable = *tree.children(anchor).first()?;
                if tree.children(editable).is_empty() {
                    return None;
                }
                let to_root = owner.transform_to(editable, owner.root_id()?)?;
                let (x, y) = to_root.try_inverse()?.unproject_to_plane(at.dx, at.dy)?;
                let local = Offset::new(x, y);
                owner.hit_test_from(editable, local, kind, &mut path);
                Some(local)
            })
            .flatten();
        let probe = self.probe.borrow().clone();
        let Some((local, probe)) = local.zip(probe) else {
            return false;
        };
        // Every entry is the editable's or below it, and the editable itself takes no pointer.
        path.path()
            .iter()
            .any(|entry| probe.claims_press_on(entry, local, kind).unwrap_or(false))
    }
}
