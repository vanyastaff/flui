//! Object-safe reading of what an element publishes to its subtree.
//!
//! [`BuildContext::depend_on_inherited`](crate::BuildContext::depend_on_inherited) finds
//! the nearest provider of a type and hands its value to the caller as `&dyn Any`:
//! `&dyn BuildContext` cannot name the provider's view type, and each provider
//! element is a concrete type of its own. This trait is what the two share.
//!
//! It only reads. Who looked a provider up is the reactive graph's ledger,
//! where the element that publishes is a source (ADR-0549 §3), and no public
//! path writes it: a dependency recorded with an empty field set would read a
//! provider and never rebuild (ADR-0074 §5.5).

/// What a provider element publishes, without naming its view type.
///
/// An element answers through
/// [`ElementBase::as_inherited`](crate::view::ElementBase::as_inherited), which
/// is `None` for one that publishes nothing.
pub trait InheritedElementAccess {
    /// Visit the type of every value this element publishes to its subtree.
    ///
    /// An inherited element publishes one, its view type. The node's
    /// inherited scope registers the element under each.
    fn provided_types(&self, visit: &mut dyn FnMut(std::any::TypeId));

    /// The value this element publishes under `type_id`, or `None` when it
    /// publishes none of that type.
    ///
    /// This is the typed payload handed to the dependent's `BuildContext`: the
    /// caller downcasts [`ProvidedRef::value`] to the type it asked for.
    fn provided(&self, type_id: std::any::TypeId) -> Option<ProvidedRef<'_>>;
}

/// One value a provider element publishes, as a dependent reads it.
#[derive(Clone, Copy)]
pub struct ProvidedRef<'a> {
    /// The value, to downcast to the type it was asked for.
    pub value: &'a dyn std::any::Any,
    /// The field a dependent of this value records, when the provider keeps
    /// one field per published type. `None` for an inherited view, whose
    /// dependents record the fields they name themselves.
    pub(crate) field: Option<crate::view::FieldSet>,
    /// The provider's source in the reactive graph, which a lookup is an edge
    /// to. `None` when the graph had closed before the provider first
    /// published.
    pub(crate) source: Option<crate::reactive::SignalSlot>,
}

impl std::fmt::Debug for ProvidedRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProvidedRef").finish_non_exhaustive()
    }
}
