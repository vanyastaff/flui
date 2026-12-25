//! The data a parent stores on each child: its offset and whatever its
//! layout reads per child (flex factor, stack insets, sliver slot, table
//! cell).
//!
//! ```text
//! ParentData (trait)
//! ├── BoxParentData                     offset only (Wrap, ListBody, single-child)
//! ├── FlexParentData                    Row, Column
//! ├── StackParentData                   Stack, Positioned
//! ├── MultiChildLayoutParentData        CustomMultiChildLayout
//! ├── TableCellParentData               Table
//! ├── SliverParentData                  slivers in a viewport
//! ├── SliverPhysicalParentData
//! ├── SliverCrossAxisParentData
//! ├── SliverMultiBoxAdaptorParentData   lazy lists and grids
//! └── CellParentData                    lazy cells of a two-axis viewport
//! ```
//!
//! Siblings are the parent's ordered `children` list in the render tree, so
//! no parent data links its neighbours. Every type is `Hash + Eq` so a layout
//! cache can key on it.

use std::any::Any;
use std::fmt::Debug;

mod box_parent_data;
mod box_variants;
mod lazy_slot;
mod sliver_cross_axis;
mod sliver_parent_data;
mod sliver_variants;
mod table_text;

pub use box_parent_data::BoxParentData;
pub use box_variants::{
    FlexFit, FlexParentData, HorizontalInsets, MultiChildLayoutParentData, StackParentData,
};
pub use lazy_slot::{CellParentData, LazyParentData, LazySlot, lazy_slot_of};
pub(crate) use sealed::CloneParentData;
pub use sliver_cross_axis::{SliverCrossAxisAllocation, SliverCrossAxisParentData};
pub use sliver_parent_data::SliverParentData;
pub use sliver_variants::{SliverMultiBoxAdaptorParentData, SliverPhysicalParentData, SliverSlot};
pub use table_text::{TableCellParentData, TableCellVerticalAlignment};

/// Metadata stored on children by parent render objects.
///
/// Different layout protocols require different parent data types.
/// For example, box layout uses [`BoxParentData`] to store child offsets,
/// while sliver layout uses [`SliverParentData`] for logical positioning.
///
/// # Downcasting
///
/// Use `downcast_ref::<T>()` and `downcast_mut::<T>()` to access
/// concrete parent data types.
///
/// # Cloning
///
/// A parent data type is `Clone`, and `Box<dyn ParentData>` is `Clone`
/// through it: the copy is the concrete type's own `clone`. The intrinsic and
/// dry query walks read a child's parent data through such a copy; the layout
/// walk lends it instead of copying it.
///
/// # Example
///
/// ```
/// use flui_rendering::parent_data::{ParentData, BoxParentData};
///
/// fn access_offset(data: &dyn ParentData) {
///     if let Some(box_data) = data.downcast_ref::<BoxParentData>() {
///         println!("Offset: {:?}", box_data.offset);
///     }
/// }
/// ```
///
/// # Implementation
///
/// ```
/// use flui_rendering::parent_data::ParentData;
///
/// #[derive(Debug, Clone, Default)]
/// struct CustomParentData {
///     custom_field: f64,
/// }
///
/// impl ParentData for CustomParentData {}
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be attached to a child as parent data",
    label = "missing `impl ParentData for {Self}`",
    note = "`impl ParentData for {Self} {{}}` is enough (every method has a default) provided `{Self}` is `Debug + Clone + 'static`"
)]
pub trait ParentData: Debug + Any + sealed::CloneParentData {
    /// Called when render object is removed from tree.
    ///
    /// Override to clean up resources (listeners, subscriptions, etc).
    /// Default implementation does nothing.
    fn detach(&mut self) {}

    /// Writes what the view that configures this child set: a flex factor, a stack position, a
    /// layout id. The render tree's snapshot writes these on the child's node after the child's
    /// own fields, so a seam's `Configuration` record holds them.
    ///
    /// A field is named `parent.<name>`, so it never shares a name with the child's own. What
    /// the parent's layout writes (an offset) is not one of them: the tree reports where the
    /// parent put the child as the node's fact `offset`. A field the view left unset is not
    /// written, so a child whose parent data its parent created by default describes as one
    /// with none. Writes nothing by default.
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let _ = out;
    }
}

impl dyn ParentData {
    /// Returns `true` if the concrete type behind this trait object is `T`.
    #[must_use]
    pub fn is<T: ParentData>(&self) -> bool {
        (self as &dyn Any).is::<T>()
    }

    /// Returns the concrete `T` behind this trait object, or `None` for another type.
    #[must_use]
    pub fn downcast_ref<T: ParentData>(&self) -> Option<&T> {
        (self as &dyn Any).downcast_ref::<T>()
    }

    /// Mutable counterpart to `downcast_ref`.
    #[must_use]
    pub fn downcast_mut<T: ParentData>(&mut self) -> Option<&mut T> {
        (self as &mut dyn Any).downcast_mut::<T>()
    }
}

/// The copy behind `Box<dyn ParentData>: Clone`: std's `Clone` is not object
/// safe, so a `&dyn ParentData` copies itself through this supertrait.
///
/// The trait is sealed: its module is private, so no type outside this crate
/// names it, and the blanket implementation is the only one. A type is parent
/// data only if it is `Clone`, and its copy is its `Clone`.
pub(crate) mod sealed {
    use super::ParentData;

    pub trait CloneParentData {
        /// A boxed copy of `self`.
        #[must_use]
        fn clone_box(&self) -> Box<dyn ParentData>;
    }

    impl<T: ParentData + Clone> CloneParentData for T {
        fn clone_box(&self) -> Box<dyn ParentData> {
            Box::new(self.clone())
        }
    }
}

impl Clone for Box<dyn ParentData> {
    fn clone(&self) -> Self {
        (**self).clone_box()
    }
}
