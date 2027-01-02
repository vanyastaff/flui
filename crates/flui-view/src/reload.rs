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

/// An element type [`adopt`] can move: one the derives and the `impl_*_view!` macros mount, each
/// with the [`ElementKind`] variant its family is stored in.
pub trait Adoptable: ElementBase + Sized + sealed::Sealed {
    /// The element, stored as its family is.
    #[doc(hidden)]
    fn into_kind(self: Box<Self>) -> ElementKind;

    /// Whether what the element owns outside its allocation, a render view's render object,
    /// fits this image (`moving: false`), or move it behind this image's vtables (`moving: true`),
    /// which [`adopt`] does only after the element moved, once both fit. `false` when it does not
    /// fit (its size or alignment changed), which leaves it as it was.
    #[doc(hidden)]
    fn adopt_parts(&self, moving: bool) -> bool;
}

mod sealed {
    pub trait Sealed {}
}

/// Takes an element an earlier image built and returns it behind this image's vtable.
/// Monomorphized in the image that calls it, which is what moves the element.
///
/// An element of another type is [`Adoption::NotThis`]; one of `E`'s `TypeId` whose size or
/// alignment, as the vtable it arrives with states them, is not `E`'s here is
/// [`Adoption::Refused`], and so is a render view's element whose render object's size or
/// alignment is not its type's here, and a parent-data view's element whose parent data layout,
/// as its own image wrote it, is not its type's here. All are handed back untouched, so an
/// element and what it owns in the render tree always run the code of one image. An adopted
/// render view's element moved its render object in the render tree too.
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
    // The element's memory is an `E`'s, so this image may read it as one. The parent data it
    // wrote on its render children was laid out by its own image: `base` answers through the
    // vtable it arrives with, the downcast through this image's.
    let fits = erased.downcast_ref::<E>().is_some_and(|element| {
        ElementBase::parent_data_layout(element) == base.parent_data_layout()
            && element.adopt_parts(false)
    });
    if !fits {
        return Adoption::Refused(element);
    }
    let erased: Box<dyn Any> = element.into_boxed();
    let Ok(element) = erased.downcast::<E>() else {
        unreachable!("BUG: the TypeId was compared above")
    };
    let moved = element.adopt_parts(true);
    assert!(moved, "BUG: the render object was found to fit above");
    Adoption::Adopted(element.into_kind())
}

/// Whether the render object `render_id` names fits the vtable this image compiled for `R`
/// (`moving: false`), or moves it there (`moving: true`, `PipelineOwner::rebox_render_object`);
/// an element mounted with no pipeline owns none.
fn rebox_render_object<P, R>(
    render_id: Option<flui_foundation::RenderId>,
    pipeline: Option<&flui_rendering::pipeline::PipelineCell>,
    moving: bool,
) -> bool
where
    P: flui_rendering::protocol::Protocol,
    R: flui_rendering::traits::RenderObject<P>,
{
    match (render_id, pipeline) {
        (Some(id), Some(pipeline)) if moving => {
            pipeline.with_mut(|pipeline| pipeline.rebox_render_object::<P, R>(id))
        }
        (Some(id), Some(pipeline)) => {
            pipeline.with(|pipeline| pipeline.can_rebox_render_object::<P, R>(id))
        }
        _ => true,
    }
}

/// One `Adoptable` impl per element type a view family mounts, stored via
/// `ElementKind::$ctor` behind the family's sub-trait, with the bounds of the family's
/// `ElementKind` constructor, and the body of its `adopt_parts`.
macro_rules! adoptable {
    ($(
        $family:ident: Element<V, $arity:ident, $behavior:ty>
            => $ctor:ident($base:ident) |$element:ident, $moving:ident| $parts:expr;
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
                ElementKind::$ctor(self)
            }

            fn adopt_parts(&self, moving: bool) -> bool {
                let ($element, $moving) = (self, moving);
                $parts
            }
        }
    )*};
}

adoptable! {
    StatelessView: Element<V, Single, StatelessBehavior> => from_stateless(StatelessElementBase)
        |_element, _moving| true;
    StatefulView: Element<V, Single, StatefulBehavior<V>> => from_stateful(StatefulElementBase)
        |_element, _moving| true;
    AnimatedView: Element<V, Single, AnimatedBehavior<V>> => from_stateful(StatefulElementBase)
        |_element, _moving| true;
    ProxyView: Element<V, Single, ProxyBehavior> => from_proxy(ProxyElementBase) |_element, _moving| true;
    ParentDataView: Element<V, Single, ParentDataBehavior> => from_proxy(ProxyElementBase)
        |_element, _moving| true;
    InheritedView: Element<V, Single, InheritedBehavior<V>> => from_inherited(InheritedElementBase)
        |_element, _moving| true;
    RenderView: Element<V, Variable, RenderBehavior<V>> => from_render(RenderElementBase)
        |element, moving| rebox_render_object::<V::Protocol, V::RenderObject>(
            ElementBehavior::render_id(element.behavior()),
            element.core().pipeline_owner(),
            moving,
        );
    StatefulRenderView: Element<V, Variable, StatefulRenderBehavior<V>>
        => from_render(RenderElementBase)
        |element, moving| rebox_render_object::<V::Protocol, V::RenderObject>(
            ElementBehavior::render_id(element.behavior()),
            element.core().pipeline_owner(),
            moving,
        );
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

/// One adopter entry in the table of the image this expands in (ADR-0394 §2), for the concrete
/// view type `$view` whose element is `$element`. ELF and PE give a section's bounds to a section
/// named for them; Mach-O names a segment and a section.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios", windows))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_entry {
    ($view:ty, $element:ty) => {
        const _: () = {
            #[allow(
                unsafe_code,
                reason = "ADR-0394 §2: the image's adopter table is a link section, read only by its own entry"
            )]
            #[used]
            #[cfg_attr(target_os = "linux", unsafe(link_section = "flui_adopters"))]
            #[cfg_attr(
                any(target_os = "macos", target_os = "ios"),
                unsafe(link_section = "__DATA,__flui_adopters,regular,no_dead_strip")
            )]
            #[cfg_attr(windows, unsafe(link_section = ".flui_ad$m"))]
            static ENTRY: $crate::dev_reload::AdopterEntry = $crate::dev_reload::AdopterEntry::new(
                ::core::any::type_name::<$view>,
                $crate::dev_reload::Adopter::new($crate::reload::adopt::<$element>),
            );
        };
    };
}

/// A host that loads no image writes no entry (ADR-0394 §6).
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios", windows)))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_entry {
    ($view:ty, $element:ty) => {};
}

/// The adopter table of the image this expands in, as a `&'static [AdopterEntry]`. The image's
/// entry calls it, so the section bounds it names are that image's own. It writes one empty
/// entry, so that every image has the section its bounds name.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_table {
    () => {{
        #[allow(
            unsafe_code,
            reason = "ADR-0394 §2: the bounds of this image's adopter section, which only its entries fill"
        )]
        fn table() -> &'static [$crate::dev_reload::AdopterEntry] {
            #[used]
            #[cfg_attr(target_os = "linux", unsafe(link_section = "flui_adopters"))]
            #[cfg_attr(
                any(target_os = "macos", target_os = "ios"),
                unsafe(link_section = "__DATA,__flui_adopters,regular,no_dead_strip")
            )]
            static EMPTY: $crate::dev_reload::AdopterEntry = $crate::dev_reload::AdopterEntry::NONE;
            unsafe extern "Rust" {
                #[cfg_attr(target_os = "linux", link_name = "__start_flui_adopters")]
                #[cfg_attr(
                    any(target_os = "macos", target_os = "ios"),
                    link_name = "\x01section$start$__DATA$__flui_adopters"
                )]
                static START: $crate::dev_reload::AdopterEntry;
                #[cfg_attr(target_os = "linux", link_name = "__stop_flui_adopters")]
                #[cfg_attr(
                    any(target_os = "macos", target_os = "ios"),
                    link_name = "\x01section$end$__DATA$__flui_adopters"
                )]
                static STOP: $crate::dev_reload::AdopterEntry;
            }
            let _ = &EMPTY;
            // SAFETY: the linker bounds this image's section with these two symbols, and only
            // `__adopter_entry!` and the empty entry above write it.
            unsafe { $crate::dev_reload::AdopterEntry::section(&raw const START, &raw const STOP) }
        }
        table()
    }};
}

/// On Windows the linker orders the sections of one name by the suffix after `$`, so the bounds
/// are two empty arrays of this image in `$a` and `$z` around the `$m` the entries are written in.
#[cfg(windows)]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_table {
    () => {{
        #[allow(
            unsafe_code,
            reason = "ADR-0394 §2: the bounds of this image's adopter section, which only its entries fill"
        )]
        fn table() -> &'static [$crate::dev_reload::AdopterEntry] {
            #[used]
            #[unsafe(link_section = ".flui_ad$a")]
            static START: [$crate::dev_reload::AdopterEntry; 0] = [];
            #[used]
            #[unsafe(link_section = ".flui_ad$z")]
            static STOP: [$crate::dev_reload::AdopterEntry; 0] = [];
            // SAFETY: the linker places this image's `.flui_ad$m` between the two bounds, padded
            // only with zeros, which are empty entries.
            unsafe { $crate::dev_reload::AdopterEntry::section(START.as_ptr(), STOP.as_ptr()) }
        }
        table()
    }};
}

/// A host that loads no image has an empty table (ADR-0394 §6).
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios", windows)))]
#[doc(hidden)]
#[macro_export]
macro_rules! __adopter_table {
    () => {{
        let table: &'static [$crate::dev_reload::AdopterEntry] = &[];
        table
    }};
}
