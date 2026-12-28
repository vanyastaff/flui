// PORT-TARGET: flui-widgets animated widgets, flui-animation
//! AnimatedView - Views that automatically rebuild when animations change.
//!
//! AnimatedViews provide automatic subscription to Animation/Listenable
//! changes, eliminating boilerplate code for animated widgets.

use flui_foundation::Listenable;

use super::stateful::StatefulView;

/// A View that automatically rebuilds when an animation changes.
///
/// AnimatedViews combine StatefulView with automatic Listenable subscription.
/// When the listenable changes, the element is automatically marked dirty and
/// rebuilt.
///
/// # Example
///
/// ```rust
/// use std::rc::Rc;
///
/// use flui_animation::Animation;
/// use flui_foundation::Listenable;
/// use flui_view::{
///     AnimatedView, BoxedView, BuildContext, IntoView, LifecycleContext, StatefulView, ViewState,
///     impl_animated_view,
/// };
///
/// #[derive(Clone)]
/// struct FadeTransition {
///     opacity: Rc<dyn Animation<f64>>,
///     child: BoxedView,
/// }
///
/// // The state is a `StatefulView`'s; `AnimatedView` adds what to listen to.
/// impl StatefulView for FadeTransition {
///     type State = FadeTransitionState;
///
///     fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
///         FadeTransitionState
///     }
/// }
///
/// impl AnimatedView for FadeTransition {
///     fn listenable(&self) -> Rc<dyn Listenable> {
///         // An animation is a listenable.
///         self.opacity.clone()
///     }
/// }
/// impl_animated_view!(FadeTransition);
///
/// struct FadeTransitionState;
///
/// impl ViewState<FadeTransition> for FadeTransitionState {
///     fn build(&self, view: &FadeTransition, _ctx: &dyn BuildContext) -> impl IntoView {
///         // Read on every change of the animation; an opacity view would
///         // paint the child at it.
///         let _opacity = view.opacity.value();
///         view.child.clone()
///     }
/// }
/// ```
pub trait AnimatedView: StatefulView {
    /// Get the Listenable to subscribe to.
    ///
    /// Typically this is an `Animation<T>`, which implements Listenable.
    /// When the listenable changes, the element is automatically marked
    /// dirty and rebuilt.
    ///
    /// # Returns
    ///
    /// A Listenable that should trigger rebuilds when it changes.
    fn listenable(&self) -> std::rc::Rc<dyn Listenable>;
}

/// Implement View for an AnimatedView type.
///
/// This macro creates the View implementation for an AnimatedView type,
/// using AnimatedBehavior for automatic listener management.
///
/// ```rust,ignore
/// impl AnimatedView for MyFadeTransition {
///     type State = FadeTransitionState;
///     // ...
/// }
/// impl_animated_view!(MyFadeTransition);
///
/// // A view with a `CreationSite` field reports it through `View::creation_site`:
/// impl_animated_view!(MyFadeTransition, site = site);
/// ```
#[macro_export]
macro_rules! impl_animated_view {
    ($ty:ty $(, site = $field:ident)?) => {
        impl $crate::View for $ty {
            $crate::__adopt_element!($crate::element::AnimatedElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> $crate::element::ElementKind {
                $crate::element::ElementKind::animated(self)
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
        $crate::__adopter_entry!($ty, $crate::element::AnimatedElement<$ty>);
    };
}
