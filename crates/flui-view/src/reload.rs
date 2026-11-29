//! Adoption of an element into the image of the application's code now loaded (ADR-0394 §2).
//!
//! A development build loads each edit of the application's crates as a new image. An element an
//! earlier image built keeps that image's vtable, so it runs the old code. [`adopt`], compiled in
//! the image that calls it, takes such an element and returns the same allocation behind the
//! calling image's vtable: every method of the element then runs that image's code.
//!
//! What makes the allocation's memory an `E` of the calling image is held outside this module,
//! in order (ADR-0394 §3): the loop adopts only into an image built with the layout the tree was
//! composed from; `adopt` refuses an element whose `TypeId` is not `E`'s; and it refuses one
//! whose size or alignment, read through the vtable it arrives with, differs from `E`'s. The
//! module is safe code: `Box<dyn Any>::downcast` moves the allocation once the `TypeId` matched.
//!
//! Compiled only under `cfg(flui_dev_reload)`, which `flui run` passes to a development build,
//! or with the `testing` feature, whose tests adopt within one image.

use std::any::{Any, TypeId};

use crate::element::{
    AnimatedBehavior, Element, ElementBehavior, ElementKind, InheritedBehavior, ParentDataBehavior,
    ProxyBehavior, RenderBehavior, Single, StatefulBehavior, StatefulRenderBehavior,
    StatelessBehavior, Variable,
};
use crate::view::{
    AnimatedView, ElementBase, InheritedView, ParentDataView, ProxyView, RenderView,
    StatefulRenderView, StatefulView, StatelessView,
};

/// What [`adopt`] did with an element.
#[derive(Debug)]
#[non_exhaustive]
pub enum Adoption {
    /// The same allocation, behind the calling image's vtable.
    Adopted(ElementKind),
    /// Not an `E`: handed back untouched.
    NotThis(ElementKind),
    /// An `E` by `TypeId` whose size or alignment differs: handed back untouched.
    Refused(ElementKind),
}

impl Adoption {
    /// The element, adopted or handed back.
    #[must_use]
    pub fn into_element(self) -> ElementKind {
        match self {
            Self::Adopted(element) | Self::NotThis(element) | Self::Refused(element) => element,
        }
    }
}

/// An element type [`adopt`] can move: one the derives and the `impl_*_view!` macros mount, each
/// with the [`ElementKind`] variant its family is stored in.
pub trait Adoptable: ElementBase + Sized + sealed::Sealed {
    /// The element, stored as its family is.
    #[doc(hidden)]
    fn into_kind(self: Box<Self>) -> ElementKind;
}

mod sealed {
    pub trait Sealed {}
}

/// Takes an element an earlier image built and returns it behind this image's vtable.
/// Monomorphized in the image that calls it, which is what moves the element.
///
/// An element of another type is [`Adoption::NotThis`]; one of `E`'s `TypeId` whose size or
/// alignment, as the vtable it arrives with states them, is not `E`'s here is
/// [`Adoption::Refused`]. Both are handed back untouched.
#[must_use]
pub fn adopt<E: Adoptable>(element: ElementKind) -> Adoption {
    let base = element.element();
    let erased: &dyn Any = base;
    if erased.type_id() != TypeId::of::<E>() {
        return Adoption::NotThis(element);
    }
    if size_of_val(base) != size_of::<E>() || align_of_val(base) != align_of::<E>() {
        return Adoption::Refused(element);
    }
    let erased: Box<dyn Any> = element.into_boxed();
    match erased.downcast::<E>() {
        Ok(element) => Adoption::Adopted(element.into_kind()),
        Err(_) => unreachable!("BUG: the TypeId was compared above"),
    }
}

/// One `Adoptable` impl per element type a view family mounts, stored as
/// `ElementKind::$variant` behind the family's sub-trait, with the bounds of the family's
/// `ElementKind` constructor.
macro_rules! adoptable {
    ($(
        $family:ident: Element<V, $arity:ident, $behavior:ty>
            => $variant:ident($base:ident);
    )*) => {$(
        impl<V> sealed::Sealed for Element<V, $arity, $behavior>
        where
            V: $family + Clone + 'static,
            $behavior: ElementBehavior<V, $arity>,
            Element<V, $arity, $behavior>: crate::element::$base,
        {
        }

        impl<V> Adoptable for Element<V, $arity, $behavior>
        where
            V: $family + Clone + 'static,
            $behavior: ElementBehavior<V, $arity>,
            Element<V, $arity, $behavior>: crate::element::$base,
        {
            fn into_kind(self: Box<Self>) -> ElementKind {
                ElementKind::$variant(self)
            }
        }
    )*};
}

adoptable! {
    StatelessView: Element<V, Single, StatelessBehavior> => Stateless(StatelessElementBase);
    StatefulView: Element<V, Single, StatefulBehavior<V>> => Stateful(StatefulElementBase);
    AnimatedView: Element<V, Single, AnimatedBehavior<V>> => Stateful(StatefulElementBase);
    ProxyView: Element<V, Single, ProxyBehavior> => Proxy(ProxyElementBase);
    ParentDataView: Element<V, Single, ParentDataBehavior> => Proxy(ProxyElementBase);
    InheritedView: Element<V, Single, InheritedBehavior<V>> => Inherited(InheritedElementBase);
    RenderView: Element<V, Variable, RenderBehavior<V>> => RenderVariable(RenderElementBase);
    StatefulRenderView: Element<V, Variable, StatefulRenderBehavior<V>>
        => RenderVariable(RenderElementBase);
}

/// `View::adopt_element` for a view type that mounts `$element`, which the derives and the
/// `impl_*_view!` macros write inside their `impl View`. The cfg is this crate's, so an
/// application's crate names none.
#[doc(hidden)]
#[macro_export]
macro_rules! __adopt_element {
    ($element:ty) => {
        fn adopt_element(&self, element: $crate::element::ElementKind) -> $crate::reload::Adoption {
            $crate::reload::adopt::<$element>(element)
        }
    };
}
