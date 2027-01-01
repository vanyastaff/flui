//! Support helpers shared across widget families. The impl macro is also
//! exported, doc-hidden, through [`crate::__private`] for the sibling
//! `flui-*` widget crates.

use flui_platform::input::keyboard::Modifiers;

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

/// Ownership slot for a widget controller or handle that may either be
/// caller-supplied (`External`) or lazily owned by state (`Owned`).
///
/// Reconciling through [`Self::reconcile`] handles all four transitions
/// (`Owned <-> External`, `External(A) -> External(B)`, `Owned -> Owned`)
/// exhaustively so `Some -> None` detaches cannot be forgotten.
#[derive(Debug)]
pub(crate) enum ControllerBinding<T> {
    Owned(T),
    External(T),
}

/// Outcome of reconciling a [`ControllerBinding`] against a rebuilt view's
/// `Option<T>`.
#[derive(Debug)]
pub(crate) enum BindingChange<T> {
    Unchanged,
    Replaced {
        #[expect(
            dead_code,
            reason = "carried for callers that retire or dispose the outgoing controller"
        )]
        outgoing: T,
        #[expect(
            dead_code,
            reason = "carried for callers that dispose only owned controllers"
        )]
        was_owned: bool,
    },
}

impl<T> ControllerBinding<T> {
    pub(crate) fn mount(external: Option<T>, make_owned: impl FnOnce() -> T) -> Self {
        match external {
            Some(c) => Self::External(c),
            None => Self::Owned(make_owned()),
        }
    }

    pub(crate) fn get(&self) -> &T {
        match self {
            Self::Owned(c) | Self::External(c) => c,
        }
    }

    pub(crate) fn into_inner(self) -> T {
        match self {
            Self::Owned(c) | Self::External(c) => c,
        }
    }

    #[must_use]
    pub(crate) fn reconcile(
        &mut self,
        new_external: Option<T>,
        same: impl FnOnce(&T, &T) -> bool,
        make_owned: impl FnOnce(&T) -> T,
    ) -> BindingChange<T> {
        let next = match (&*self, new_external) {
            (Self::Owned(_), None) => return BindingChange::Unchanged,
            (Self::External(cur), Some(ext)) if same(cur, &ext) => return BindingChange::Unchanged,
            (_, Some(ext)) => Self::External(ext),
            (Self::External(cur), None) => Self::Owned(make_owned(cur)),
        };
        let was_owned = matches!(self, Self::Owned(_));
        let outgoing = std::mem::replace(self, next).into_inner();
        BindingChange::Replaced {
            outgoing,
            was_owned,
        }
    }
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
