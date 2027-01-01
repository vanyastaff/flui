//! ProxyView - Single-child wrapper Views.
//!
//! ProxyViews are Views that have exactly one child and typically add
//! some behavior or configuration without creating a RenderObject.

use super::into_view::BoxedView;

/// A View that wraps a single child without creating a RenderObject.
///
/// ProxyViews are used for:
/// - Adding behavior (gesture detection, focus handling)
/// - Providing configuration (themes, localization)
/// - Composition without visual representation
///
/// `InheritedView` and `ParentDataView` are separate traits.
///
/// # Example
///
/// ```rust
/// use flui_view::{BoxedView, ProxyView};
/// use std::rc::Rc;
///
/// #[derive(Clone)]
/// struct GestureDetector {
///     on_tap: Option<Rc<dyn Fn()>>,
///     child: BoxedView,
/// }
///
/// impl ProxyView for GestureDetector {
///     fn child(&self) -> &BoxedView {
///         &self.child
///     }
/// }
/// flui_view::impl_proxy_view!(GestureDetector);
/// ```
pub trait ProxyView: Clone + 'static + Sized {
    /// Get the child View.
    fn child(&self) -> &BoxedView;
}

/// Implement View for a ProxyView type.
///
/// This macro creates the View implementation for a ProxyView type.
///
/// ```rust,ignore
/// impl ProxyView for MyGestureDetector {
///     fn child(&self) -> &BoxedView { &self.child }
/// }
/// impl_proxy_view!(MyGestureDetector);
///
/// // A view with a `CreationSite` field reports it through `View::creation_site`:
/// impl_proxy_view!(MyGestureDetector, site = site);
/// ```
#[macro_export]
macro_rules! impl_proxy_view {
    ($ty:ty $(, site = $field:ident)?) => {
        impl $crate::View for $ty {
            $crate::__adopt_element!($crate::element::ProxyElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> $crate::element::ElementKind {
                $crate::element::ElementKind::proxy(self)
            }

            fn declared_at(&self) -> $crate::__private::CreationSite {
                $crate::__private::CreationSite::here()
            }

            $(
                fn creation_site(&self) -> $crate::__private::CreationSite {
                    self.$field
                }
            )?
        }
        $crate::__adopter_entry!($ty, $crate::element::ProxyElement<$ty>);
    };
}

// NOTE: ProxyElement implementation has been moved to unified Element
// architecture. See crates/flui-view/src/element/typed_element.rs and
// element/behavior.rs The type alias is exported from element/mod.rs:
//   pub type ProxyElement<V> = Element<V, Single, ProxyBehavior>;
