//! View traits - immutable UI configuration.
//!
//! This module contains the core View traits that define how UI is declared.
//! Views are the "what" of UI - they describe what should be rendered,
//! while Elements handle the "how" of managing lifecycle and state.
//!
//! # View Types
//!
//! - [`View`] - Base trait for all Views
//! - [`StatelessView`] - Views without internal state
//! - [`StatefulView`] - Views with persistent mutable state
//! - [`AnimatedView`] - Views that automatically rebuild when animations change
//! - [`InheritedView`] - Views that provide data to descendants
//! - [`RenderView`] - Views that create RenderObjects
//! - [`ConfiguredView`] - Views that say what their render object is configured with
//! - [`ProxyView`] - Single-child wrapper Views
//! - [`ParentDataView`] - Views that configure parent data on RenderObjects
//! - [`ErrorView`] - View displayed when build fails

mod animated;
mod configured;
pub mod equal;
mod error;
mod inherited;
mod into_view;
pub(crate) use into_view::shared_view_of;
pub mod memo;
mod parent_data;
mod proxy;
mod render;
mod root;
mod stateful;
mod stateful_render;
mod stateless;
mod view;

pub use animated::AnimatedView;
pub use configured::ConfiguredView;
pub use error::{ErrorView, ErrorViewBuilder, FrameworkError};
// The containment substitute-view factory: `ErrorView`'s own
// concept, so it lives beside `ErrorView` rather than in `tree::element_tree`.
// Crate-internal: every seam that puts an error view in the tree gets it here.
pub(crate) use error::{FailureSubstitute, NoErrorViewAbove, recovery_view_for};
// Each derive is exported beside the trait it serves, under the trait's name:
// importing `StatelessView` brings the trait and `#[derive(StatelessView)]`
// together, as `Clone` or `serde::Serialize` do.
pub use equal::ViewValue;
pub use flui_macros::{InheritedData, StatefulView, StatelessView, ViewValue};
pub(crate) use inherited::followed;
pub use inherited::{FieldMask, FieldSet, InheritedData, InheritedView};
pub use into_view::{BoxedElement, BoxedView, IntoElement, IntoView, ViewExt};
pub use memo::Memo;
pub use parent_data::{ParentDataConfig, ParentDataView};
pub use proxy::ProxyView;
pub(crate) use render::RenderUpdate;
pub use render::{RenderObjectContext, RenderObjectContextError, RenderView};
pub use root::{RootRenderElement, RootRenderView};
pub use stateful::{StatefulView, ViewState};
pub use stateful_render::{RenderViewState, StatefulRenderView};
pub use stateless::StatelessView;
pub use view::{ChildViews, ElementBase, ElementDepth, View};
