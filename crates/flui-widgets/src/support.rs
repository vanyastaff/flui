//! Support helpers shared across widget families. The impl macro is also
//! exported, doc-hidden, through [`crate::__private`] for the sibling
//! `flui-*` widget crates. The event-callback adapters store a user's
//! `Fn(&mut EventContext<'_>, ..) -> R` so that its outcome is reported.

use std::rc::Rc;

use flui_platform::input::keyboard::Modifiers;
use flui_view::{EventContext, EventOutcome};

#[cfg(test)]
pub(crate) mod child_process;
pub(crate) mod retirement;
#[cfg(test)]
pub(crate) mod test_cases;

/// The ordinary command dimensions, independent of incidental source state.
/// Explicit AltGraph owns Control/Alt aliases; Meta and Shift remain commands.
/// The source flags are unchanged and remain available to raw input handlers.
#[inline]
pub(crate) fn command_modifiers(observed: Modifiers) -> Modifiers {
    let alt_graph = observed.contains(Modifiers::ALT_GRAPH);
    let mut commands = Modifiers::NONE;
    for (modifier, admitted) in [
        (Modifiers::CONTROL, !alt_graph),
        (Modifiers::ALT, !alt_graph),
        (Modifiers::META, true),
        (Modifiers::SHIFT, true),
    ] {
        if admitted && observed.contains(modifier) {
            commands |= modifier;
        }
    }
    commands
}

/// Whether `modifiers` holds any of `Control`, `Alt`, or `Meta` (excluding `Shift`).
#[inline]
pub(crate) fn has_any_command_modifier(modifiers: Modifiers) -> bool {
    modifiers.contains(Modifiers::CONTROL)
        || modifiers.contains(Modifiers::ALT)
        || modifiers.contains(Modifiers::META)
}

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
    ($ty:ident) => {
        impl<C> ::flui_view::View for $ty<C>
        where
            C: ::flui_view::ViewSeq + ::core::clone::Clone + 'static,
        {
            ::flui_view::__adopt_element!(::flui_view::element::RenderElement<Self>);

            fn create_element(self: std::rc::Rc<Self>) -> ::flui_view::element::ElementKind {
                ::flui_view::element::ElementKind::render_variable(self)
            }
        }
    };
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
        }
    };
}

pub(crate) use crate::__generic_render_view_element as generic_render_view_element;

/// A stored no-argument event callback.
pub(crate) type EventCallback = Rc<dyn Fn(&mut EventContext<'_>)>;

/// A stored event callback that also receives a value.
pub(crate) type ValueCallback<D> = Rc<dyn Fn(&mut EventContext<'_>, D)>;

/// Store a no-argument event callback, adapted to report its outcome: a
/// refused signal write is logged at the dispatch boundary (ADR-0086).
pub(crate) fn event_callback<F, R>(callback: F) -> EventCallback
where
    F: Fn(&mut EventContext<'_>) -> R + 'static,
    R: EventOutcome,
{
    Rc::new(move |ctx: &mut EventContext<'_>| callback(ctx).report())
}

/// [`event_callback`] for a callback that also receives a value by value
/// (gesture details, the new focus state).
pub(crate) fn value_callback<D, F, R>(callback: F) -> ValueCallback<D>
where
    D: 'static,
    F: Fn(&mut EventContext<'_>, D) -> R + 'static,
    R: EventOutcome,
{
    Rc::new(move |ctx: &mut EventContext<'_>, value: D| callback(ctx, value).report())
}

/// A stored event callback that also receives a borrowed value.
pub(crate) type RefCallback<T> = Rc<dyn Fn(&mut EventContext<'_>, &T)>;

/// [`event_callback`] for a callback that also receives a borrowed value
/// (the field's text, a pan-zoom event, a form field's value).
pub(crate) fn ref_callback<T, F, R>(callback: F) -> RefCallback<T>
where
    T: ?Sized + 'static,
    F: for<'a> Fn(&mut EventContext<'_>, &'a T) -> R + 'static,
    R: EventOutcome,
{
    Rc::new(move |ctx: &mut EventContext<'_>, value: &T| callback(ctx, value).report())
}
