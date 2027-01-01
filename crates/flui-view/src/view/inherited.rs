//! InheritedView - Views that provide data to descendants.
//!
//! InheritedViews propagate data down the tree with O(1) lookup: each
//! [`ElementNode`](crate::tree::ElementNode) carries an `inherited` map
//! (`provider view TypeId → provider ElementId`) built at mount, so
//! `ctx.depend_on::<T>()` is one hash lookup rather than an O(depth) parent
//! walk.

use super::into_view::BoxedView;

pub use flui_foundation::read_scope::{FieldMask, FieldOf, FieldSet, Fields, Observable};

/// A View that provides data to its descendants.
///
/// InheritedViews allow efficient data propagation down the tree.
/// Descendants can access the data via `ctx.depend_on::<T>()`.
///
/// # Example
///
/// ```rust
/// use flui_painting::styling::Color;
/// use flui_view::{BoxedView, BuildContext, BuildContextExt, InheritedView, IntoView};
///
/// #[derive(Clone)]
/// struct Theme {
///     primary_color: Color,
/// }
///
/// #[derive(Clone)]
/// struct ThemeProvider {
///     theme: Theme,
///     child: BoxedView,
/// }
///
/// impl InheritedView for ThemeProvider {
///     type Data = Theme;
///
///     fn data(&self) -> &Self::Data {
///         &self.theme
///     }
///
///     fn child(&self) -> &BoxedView {
///         &self.child
///     }
///
///     fn update_should_notify(&self, old: &Self) -> bool {
///         self.theme.primary_color != old.theme.primary_color
///     }
/// }
///
/// flui_view::impl_inherited_view!(ThemeProvider);
///
/// // Usage in a descendant's build: the descendant rebuilds when the color changes.
/// fn primary_color(ctx: &dyn BuildContext) -> Option<Color> {
///     ctx.depend_on::<ThemeProvider, _>(|provider| provider.theme.primary_color)
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not implement `InheritedView`",
    label = "missing `impl InheritedView for {Self}`",
    note = "an inherited view publishes `type Data` to its subtree: `impl InheritedView for {Self} {{ type Data = ..; fn data(&self) -> &Self::Data {{ .. }} fn child(&self) -> &BoxedView {{ .. }} fn update_should_notify(&self, old: &Self) -> bool {{ .. }} }}`; descendants read it with `ctx.depend_on::<{Self}>()`"
)]
pub trait InheritedView: Clone + 'static + Sized {
    /// The data type this InheritedView provides.
    type Data: 'static;

    /// Get the data to provide to descendants.
    fn data(&self) -> &Self::Data;

    /// Get the child View.
    fn child(&self) -> &BoxedView;

    /// Should dependents be notified when this View updates?
    ///
    /// Called when a new InheritedView replaces an old one. It feeds the
    /// **default** [`changed_fields`](Self::changed_fields): `true` means every
    /// field (`FieldMask::ALL`), `false` means none. The notify path reads only
    /// `changed_fields`, so a provider that overrides that method (an
    /// [`Observable`] data type) never has this one consulted: keep it
    /// consistent (`self.data != old.data`) for readers of the code, but it is
    /// not a second gate.
    fn update_should_notify(&self, old: &Self) -> bool;

    /// Which fields changed since `old`: the field-granular form of
    /// [`update_should_notify`](Self::update_should_notify).
    ///
    /// Default: [`FieldMask::ALL`] when `update_should_notify` is true and
    /// [`FieldMask::NONE`] otherwise, so a provider that never opted in keeps
    /// vanilla `InheritedWidget` behaviour. A provider whose `Data` derives
    /// [`Observable`] overrides this with `self.data().changed_fields(old.data())`,
    /// and a reader that names a field through its `FieldOf`
    /// ([`depend_on_field`](crate::BuildContextExt::depend_on_field)) is woken
    /// by a change of that field alone. The mark of the provider's source uses
    /// only this method; `update_should_notify` is its whole-type default,
    /// never a second gate.
    fn changed_fields(&self, old: &Self) -> FieldMask<Self::Data> {
        if self.update_should_notify(old) {
            FieldMask::ALL
        } else {
            FieldMask::NONE
        }
    }
}

/// Implement View for an InheritedView type.
///
/// This macro creates the View implementation for an InheritedView type.
///
/// ```rust,ignore
/// impl InheritedView for MyThemeProvider {
///     type Data = Theme;
///     // ...
/// }
/// impl_inherited_view!(MyThemeProvider);
///
/// // A view with a `CreationSite` field reports it through `View::creation_site`:
/// impl_inherited_view!(MyThemeProvider, site = site);
/// ```
#[macro_export]
macro_rules! impl_inherited_view {
    ($ty:ty $(, site = $field:ident)?) => {
        impl $crate::View for $ty {
            $crate::__adopt_element!($crate::element::InheritedElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> $crate::element::ElementKind {
                $crate::element::ElementKind::inherited(self)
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
        $crate::__adopter_entry!($ty, $crate::element::InheritedElement<$ty>);
    };
}

// NOTE: InheritedElement implementation has been moved to unified Element
// architecture. See crates/flui-view/src/element/typed_element.rs and
// element/behavior.rs The type alias is exported from element/mod.rs:
//   pub type InheritedElement<V> = Element<V, Single, InheritedBehavior<V>>;
