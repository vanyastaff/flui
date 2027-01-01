//! The `View` impl of a widget with many children. Exported, doc-hidden, through
//! [`crate::__private`] for the sibling `flui-*` widget crates.

/// Generate the `View` impl for a multi-child render-object widget generic over
/// a single [`ViewSeq`](flui_view::ViewSeq) type parameter `C`.
///
/// `flui_view::impl_render_view!` only handles concrete (non-generic) types, so
/// generic multi-child widgets (`Flex`/`Row`/`Column`/`Stack`) hand off to this
/// macro instead. It mirrors `impl_render_view!`'s body (a `RenderElement` over
/// a `RenderBehavior`) under the standard multi-child bound
/// `C: ViewSeq + Clone + 'static`.
#[doc(hidden)]
#[macro_export]
macro_rules! __generic_render_view_element {
    ($ty:ident, site = $field:ident) => {
        impl<C> ::flui_view::View for $ty<C>
        where
            C: ::flui_view::ViewSeq + ::core::clone::Clone + 'static,
        {
            ::flui_view::__adopt_element!(::flui_view::element::RenderElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> ::flui_view::element::ElementKind {
                ::flui_view::element::ElementKind::render_variable(self)
            }

            fn creation_site(&self) -> ::flui_foundation::CreationSite {
                self.$field
            }

            fn declared_at(&self) -> ::flui_foundation::CreationSite {
                ::flui_foundation::CreationSite::here()
            }
        }
    };
}

pub(crate) use crate::__generic_render_view_element as generic_render_view_element;
