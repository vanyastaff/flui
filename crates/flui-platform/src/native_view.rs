//! A view of the system inside the interface: a web page, a map, a protected video (ADR-0577).
//!
//! Such a view lies under the window's one surface and shows through a hole the frame leaves for
//! it. The thread that presents the frame says where each view stands
//! ([`SurfaceTarget::native_views_of_frame`](crate::SurfaceTarget::native_views_of_frame)), so a
//! view and its hole move together.

mod command;
mod held;
mod message;
mod placement;
mod places;
mod source;

pub use command::{FocusSide, NativeViewCommand, NativeViewEvent, NativeViewMount, NotPlaced};
pub use held::{NativeViewHost, NativeViews};
pub use message::NativeViewMessage;
pub use placement::{
    NativeViewLayer, NativeViewPlacement, NativeViewTransforms, NativeViewsOfFrame,
};
pub use places::{FramePlaces, NativeViewPlaces};
pub use source::{
    MountedNativeView, NativeContainer, NativeViewError, NativeViewEvents, NativeViewMounting,
    NativeViewReport, NativeViewSource,
};
