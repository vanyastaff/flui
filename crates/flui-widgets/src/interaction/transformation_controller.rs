//! [`TransformationController`] — the external handle for
//! [`InteractiveViewer`](crate::InteractiveViewer)'s transform.

use std::{fmt, rc::Rc};

use flui_foundation::Listenable;
use flui_foundation::geometry::Matrix4;
use flui_foundation::geometry::Offset;

use crate::scroll::scene_gestures::SceneController;

/// A shared, cheaply-cloneable handle to an `InteractiveViewer`'s
/// transformation matrix.
///
/// Every clone shares the transform and notification channel on the owning UI
/// thread through `Rc`. [`listenable`](Self::listenable) returns that same channel,
/// so subscribers can retain their subscription when given another clone.
///
/// The value defaults to [`Matrix4::identity`] — no transformation.
#[derive(Clone)]
pub struct TransformationController {
    scene: SceneController<Matrix4>,
}

impl fmt::Debug for TransformationController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = self.scene.place();
        f.debug_struct("TransformationController")
            .field("value", &value)
            .finish_non_exhaustive()
    }
}

impl Default for TransformationController {
    fn default() -> Self {
        Self::new()
    }
}

impl TransformationController {
    /// The scene the viewer's gestures move.
    pub(crate) fn scene(&self) -> &SceneController<Matrix4> {
        &self.scene
    }

    /// A controller starting at the identity matrix (no transformation).
    #[must_use]
    pub fn new() -> Self {
        Self::with_value(Matrix4::identity())
    }

    /// A controller starting at `value`.
    #[must_use]
    pub fn with_value(value: Matrix4) -> Self {
        Self {
            scene: SceneController::new(value),
        }
    }

    /// The current transform.
    #[must_use]
    pub fn value(&self) -> Matrix4 {
        self.scene.place()
    }

    /// Replaces the transform and notifies listeners if it actually changed.
    ///
    /// No clamping is applied here.
    /// `InteractiveViewer`'s own gesture handling is what runs a candidate
    /// transform through `boundary_margin`/`min_scale`/`max_scale` before
    /// writing it through this setter; a direct `set_value` call (from a
    /// test, or an external animation) bypasses those clamps entirely.
    pub fn set_value(&self, value: Matrix4) {
        self.scene.set_place(value);
    }

    /// Returns the scene point at the given viewport point.
    ///
    /// A viewport point is relative to the parent while a scene point is
    /// relative to the child, regardless of transformation. The viewport
    /// transforms as the inverse of the child (moving the child left is
    /// equivalent to moving the viewport right).
    ///
    /// Returns `viewport_point` unchanged if the current value is singular (should
    /// not happen for a matrix built solely from translation + uniform
    /// scale, but a non-invertible matrix has no meaningful scene point).
    #[must_use]
    pub fn to_scene(&self, viewport_point: Offset<f64>) -> Offset<f64> {
        let value = self.value();
        let Some(inverse) = value.try_inverse() else {
            return viewport_point;
        };
        let (x, y) = inverse.transform_point(viewport_point.dx, viewport_point.dy);
        Offset::new(x, y)
    }

    /// An `Rc<dyn Listenable>` sharing this controller's notification channel.
    ///
    /// Each call clones the existing `Rc`, retaining pointer identity without
    /// allocating a new channel. Replacing a handle with another clone therefore
    /// does not require subscribers to detach and register again.
    #[must_use]
    pub fn listenable(&self) -> Rc<dyn Listenable> {
        self.scene.listenable()
    }

    /// The number of listeners currently registered.
    ///
    /// Disposal-testing hook, mirroring `ChangeNotifier::len` — a caller
    /// that mounts a widget against this controller and unmounts it can
    /// assert this returns to `0`, proving the widget's subscription was
    /// actually removed rather than left dangling into a torn-down subtree.
    #[must_use]
    pub fn len(&self) -> usize {
        self.scene.listeners()
    }

    /// Whether any listeners are currently registered. See [`len`](Self::len).
    #[must_use]
    pub fn has_listeners(&self) -> bool {
        !self.is_empty()
    }

    /// Whether no listeners are currently registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
