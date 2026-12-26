//! Single-child layout delegate for custom layout algorithms.
//!
//! [`SingleChildLayoutDelegate`] allows users to implement custom layout
//! behavior for render objects with a single child.

use std::{any::Any, fmt::Debug};

use flui_foundation::geometry::{Offset, Size};

use crate::constraints::BoxConstraints;

/// A delegate that provides custom layout behavior for a single child.
///
/// Implement this trait to define custom layout algorithms for render objects
/// that have exactly one child. The delegate controls:
/// - The size of the parent
/// - The constraints passed to the child
/// - The position of the child within the parent
///
/// # Example
///
/// ```
/// use std::any::Any;
/// use flui_rendering::constraints::BoxConstraints;
/// use flui_rendering::delegates::SingleChildLayoutDelegate;
/// use flui_foundation::geometry::{Offset, Size};
///
/// #[derive(Debug)]
/// struct CenteringDelegate;
///
/// impl SingleChildLayoutDelegate for CenteringDelegate {
///     fn size(&self, constraints: BoxConstraints) -> Size {
///         constraints.biggest()
///     }
///
///     fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
///         constraints.loosen()
///     }
///
///     fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
///         Offset::new(
///             (size.width - child_size.width) / 2.0,
///             (size.height - child_size.height) / 2.0,
///         )
///     }
///
///     fn should_relayout(&self, _old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
///         false
///     }
/// }
/// ```
pub trait SingleChildLayoutDelegate: Any + Debug {
    /// Get the size of the parent for the given constraints.
    ///
    /// Called during layout to determine the parent's size.
    ///
    /// # Arguments
    ///
    /// * `constraints` - The constraints from the parent
    ///
    /// # Returns
    ///
    /// The size of this render object.
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    /// Get the constraints to pass to the child.
    ///
    /// Called during layout to determine what constraints the child
    /// should receive.
    ///
    /// # Arguments
    ///
    /// * `constraints` - The constraints from the parent
    ///
    /// # Returns
    ///
    /// The constraints to pass to the child.
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        constraints
    }

    /// The size the child is laid out at, whatever it would take, for a child whose size something
    /// outside the layout chose, as a compositor does for a popup. `None`, the default, lets the
    /// child take its own size under [`Self::constraints_for_child`].
    fn fixed_child_size(&self) -> Option<Size> {
        None
    }

    /// Told in a layout that gives the child its [`Self::fixed_child_size`], before the child is
    /// laid out: the size it would take under [`Self::constraints_for_child`]. Zero for a child
    /// that cannot say so without a layout.
    fn child_would_take(&self, _size: Size) {}

    /// Get the position of the child within the parent.
    ///
    /// Called after the child has been laid out to determine where
    /// to position it.
    ///
    /// # Arguments
    ///
    /// * `size` - The size of the parent
    /// * `child_size` - The size of the child after layout
    ///
    /// # Returns
    ///
    /// The offset of the child from the parent's origin.
    fn position_for_child(&self, _size: Size, _child_size: Size) -> Offset {
        Offset::ZERO
    }

    /// Position of the child during a dry query (such as
    /// `compute_dry_baseline`), without committing stateful side-effects like
    /// remembered placement sides or watches.
    ///
    /// Defaults to [`Self::position_for_child`], which is right for stateless
    /// delegates. Stateful delegates override this to compute the offset
    /// without mutating their remembered state.
    fn dry_position_for_child(&self, size: Size, child_size: Size) -> Offset {
        self.position_for_child(size, child_size)
    }

    /// Whether to relayout when the delegate changes.
    ///
    /// Called when a new instance of the delegate is provided, to check if
    /// the layout needs to be recalculated.
    ///
    /// # Arguments
    ///
    /// * `old_delegate` - The previous layout delegate
    ///
    /// # Returns
    ///
    /// `true` if layout should be recalculated, `false` otherwise.
    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool;
}

/// A layout delegate that centers the child.
#[derive(Debug, Clone, Copy, Default)]
pub struct CenterLayoutDelegate;

impl SingleChildLayoutDelegate for CenterLayoutDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        constraints.loosen()
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        Offset::new(
            (size.width - child_size.width) / 2.0,
            (size.height - child_size.height) / 2.0,
        )
    }

    fn should_relayout(&self, _old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        false
    }
}

/// A layout delegate that maintains a specific aspect ratio.
#[derive(Debug, Clone, Copy)]
pub struct AspectRatioDelegate {
    /// The desired aspect ratio (width / height).
    pub aspect_ratio: f64,
}

impl AspectRatioDelegate {
    /// Creates a new aspect ratio delegate.
    #[must_use]
    pub fn new(aspect_ratio: f64) -> Self {
        Self { aspect_ratio }
    }
}

impl SingleChildLayoutDelegate for AspectRatioDelegate {
    fn size(&self, constraints: BoxConstraints) -> Size {
        let width = constraints.max_width;
        let height = width / self.aspect_ratio;

        if height <= constraints.max_height {
            Size::new(width, height)
        } else {
            let height = constraints.max_height;
            let width = height * self.aspect_ratio;
            Size::new(width, height)
        }
    }

    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        let size = self.size(constraints);
        BoxConstraints::tight(size)
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset {
        Offset::new(
            (size.width - child_size.width) / 2.0,
            (size.height - child_size.height) / 2.0,
        )
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        if let Some(old) = (old_delegate as &dyn Any).downcast_ref::<Self>() {
            (self.aspect_ratio - old.aspect_ratio).abs() > f64::EPSILON
        } else {
            true
        }
    }
}
