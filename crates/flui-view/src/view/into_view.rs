//! `IntoView`, and the shared, type-erased `BoxedView`.
//!
//! Turns what a widget's `build` returns into a view, and any view into one shared allocation.

use std::any::Any;
use std::rc::Rc;

use crate::element::ElementKind;
use crate::seq::TuplePlace;

use super::view::View;

/// Trait for types that can be converted into a View.
///
/// This enables ergonomic composition of Views:
///
/// ```rust
/// use flui_view::{BuildContext, IntoView, StatelessView};
/// # #[derive(Clone, flui_view::StatelessView)]
/// # struct Text(String);
/// # impl Text { fn new(text: impl Into<String>) -> Self { Self(text.into()) } }
/// # impl flui_view::StatelessView for Text {
/// #     fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
/// #         flui_view::ErrorView::new(self.0.clone())
/// #     }
/// # }
///
/// #[derive(Clone, StatelessView)]
/// struct Greeting;
///
/// impl StatelessView for Greeting {
///     // Any view is `IntoView`, so `build` can name the view it returns.
///     fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
///         Text::new("Hi")
///     }
/// }
/// ```
///
/// # Implementing IntoView
///
/// Every [`View`] is `IntoView` through a blanket implementation, so a view
/// needs none of its own, and one would conflict with it. Implement it for a
/// value that is not a view but stands for one:
///
/// ```rust
/// use flui_view::IntoView;
/// # #[derive(Clone, flui_view::StatelessView)]
/// # struct Text(String);
/// # impl Text { fn new(text: impl Into<String>) -> Self { Self(text.into()) } }
/// # impl flui_view::StatelessView for Text {
/// #     fn build(&self, _ctx: &dyn flui_view::BuildContext) -> impl flui_view::IntoView {
/// #         flui_view::ErrorView::new(self.0.clone())
/// #     }
/// # }
///
/// /// A count, shown as text.
/// struct Count(u32);
///
/// impl IntoView for Count {
///     type View = Text;
///     fn into_view(self) -> Text {
///         Text::new(self.0.to_string())
///     }
/// }
///
/// let shown: Text = Count(3).into_view();
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be used where a view is expected",
    label = "not a `View`, and has no `IntoView` conversion",
    note = "every `View` is `IntoView` through a blanket impl: make `{Self}` a view (`#[derive(Clone, StatelessView)]` + `impl StatelessView for {Self}`), or implement `IntoView` for a value that converts into one"
)]
pub trait IntoView {
    /// The View type this converts into.
    type View: View;

    /// Convert this value into a View.
    fn into_view(self) -> Self::View;
}

/// Blanket implementation for types that are already Views.
impl<V: View> IntoView for V {
    type View = Self;

    #[inline]
    fn into_view(self) -> Self::View {
        self
    }
}

/// The view `view` offers, as a `V` in a shared allocation: the innermost
/// [`BoxedView`]'s own `Rc` when `view` is one, otherwise a typed clone of the
/// `V` offered by reference. `None` when the view is not a `V`.
pub(crate) fn shared_view_of<V: View + Clone>(view: &dyn View) -> Option<Rc<V>> {
    let mut effective = view;
    let mut shared: Option<&Rc<dyn View>> = None;
    while let Some(boxed) = (effective as &dyn Any).downcast_ref::<BoxedView>() {
        shared = Some(boxed.shared());
        effective = boxed.as_view();
    }
    match shared {
        Some(shared) => (Rc::clone(shared) as Rc<dyn Any>).downcast::<V>().ok(),
        None => (effective as &dyn Any)
            .downcast_ref::<V>()
            .cloned()
            .map(Rc::new),
    }
}

/// A type-erased, shared View.
///
/// Used when the concrete View type cannot be known at compile time,
/// such as in collections of heterogeneous Views, and for every child a
/// widget stores. Cloning shares the view instead of copying it, and that
/// sharing is the view's identity: an element that last took its
/// configuration from a `BoxedView` and is offered the same one again
/// (`widget.child` handed back unchanged by a parent that rebuilt) has
/// nothing to do, so it and everything below it are not built again. See
/// `ARCHITECTURE.md`, "A child the parent hands back unchanged is not built
/// again".
///
/// Boxing a `BoxedView` returns it unchanged, so a view keeps its identity
/// however many wrappers pass it along.
pub struct BoxedView {
    view: Rc<dyn View>,
    /// The place among its siblings, where a tuple of children gave it one.
    place: TuplePlace,
}

impl BoxedView {
    /// Erase `view`. A `BoxedView` comes back as it is, keeping its identity.
    pub fn new<V: View>(view: V) -> Self {
        let mut slot = Some(view);
        // `Option<V>` is `Option<BoxedView>` only when `V` is `BoxedView`.
        if let Some(erased) = (&mut slot as &mut dyn Any).downcast_mut::<Option<BoxedView>>() {
            return erased
                .take()
                .expect("BUG: the slot was filled one statement above");
        }
        Self::unplaced(Rc::new(
            slot.take()
                .expect("BUG: the slot was filled one statement above"),
        ))
    }

    /// The shared view itself, without its place.
    pub(crate) fn into_shared(self) -> Rc<dyn View> {
        self.view
    }

    /// `view` at no place of a tuple.
    pub(crate) const fn unplaced(view: Rc<dyn View>) -> Self {
        Self {
            view,
            place: TuplePlace::NONE,
        }
    }

    /// This view standing at `place` of its parent's tuple of children.
    pub(crate) fn at_place(mut self, place: TuplePlace) -> Self {
        self.place = place;
        self
    }

    /// The place in its parent's tuple of children.
    pub(crate) fn place(&self) -> TuplePlace {
        self.place
    }

    /// This view at the place of `child` among its siblings: what a parent that wraps each of its
    /// children in a view of its own gives the wrapper, so that the child inside keeps its state
    /// as it would unwrapped (ADR-0650).
    #[must_use]
    pub fn in_place_of(self, child: &Self) -> Self {
        self.at_place(child.place)
    }

    /// The erased view.
    #[must_use]
    pub fn as_view(&self) -> &dyn View {
        &*self.view
    }

    /// The shared allocation that is this view's identity.
    pub(crate) fn shared(&self) -> &Rc<dyn View> {
        &self.view
    }

    /// The view in `shared`, which becomes this view's identity. A `BoxedView`
    /// in `shared` stays a layer of its own: the dispatch unwraps it.
    pub(crate) fn from_shared(shared: Rc<dyn View>) -> Self {
        Self::unplaced(shared)
    }

    /// Create the element of the view inside, which keeps this very shared
    /// allocation as its configuration.
    pub(crate) fn create_shared_element(&self) -> ElementKind {
        Rc::clone(&self.view).create_element()
    }
}

impl From<Box<dyn View>> for BoxedView {
    fn from(view: Box<dyn View>) -> Self {
        let inner: &dyn Any = &*view;
        if inner.is::<BoxedView>() {
            let erased: Box<dyn Any> = view;
            return match erased.downcast::<BoxedView>() {
                Ok(erased) => *erased,
                Err(_) => unreachable!("BUG: the view was just checked to be a BoxedView"),
            };
        }
        Self::unplaced(Rc::from(view))
    }
}

impl Clone for BoxedView {
    fn clone(&self) -> Self {
        Self {
            view: Rc::clone(&self.view),
            place: self.place,
        }
    }
}

impl std::fmt::Debug for BoxedView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("BoxedView")
            .field(&format_args!("<{:?}>", self.view.view_type_id()))
            .finish()
    }
}

impl View for BoxedView {
    /// Creates the element of the view inside, which keeps this very shared
    /// allocation as its configuration: the first time its parent offers the
    /// same view again is known to be a no-op, and the element copies nothing.
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        Rc::clone(&self.view).create_element()
    }

    /// Adopts as the view inside does, so the element of the view it boxes is adopted by it.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn adopt_element(&self, element: crate::element::ElementKind) -> crate::reload::Adoption {
        self.view.adopt_element(element)
    }

    /// The address of the code of the view inside.
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    fn code_address(&self) -> crate::dev_reload::CodeAddress {
        self.view.code_address()
    }

    fn view_type_id(&self) -> std::any::TypeId {
        self.view.view_type_id()
    }

    fn can_update(&self, old: &dyn View) -> bool {
        self.view.can_update(old)
    }

    fn key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        self.view.key()
    }
}

/// Extension trait for boxing Views.
pub trait ViewExt: View + Sized {
    /// Erase this View's type. A [`BoxedView`] is returned as it is.
    fn boxed(self) -> BoxedView {
        BoxedView::new(self)
    }
}

impl<V: View> ViewExt for V {}

#[cfg(test)]
mod tests {
    use super::*;

    // Compile-time check that IntoView works with Views
    fn _takes_into_view<T: IntoView>(_: T) {}

    fn _assert_boxed_view_is_view(_: BoxedView) {
        // BoxedView implements View
    }
}
