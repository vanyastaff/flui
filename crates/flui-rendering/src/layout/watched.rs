//! Objects a configuration listens to while its node is mounted.

use std::fmt;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ChangeNotifier, Subscription};

use crate::RenderUpdateImpact;
use crate::pipeline::LocalRenderInvalidationHandle;

/// An object that tells when it changed, for a [`Watched`] field.
///
/// Its withdrawal takes the listener with it: nothing silences a listener that a source kept
/// after its subscription ended.
pub trait Source: 'static {
    /// Whether `other` is the same object, whose listeners hear the same changes.
    fn is_same(&self, other: &Self) -> bool;

    /// Marks `node` with `impact` at each change, until the subscription is dropped.
    ///
    /// The listener does no more than mark: a source may tell of a change inside a layout.
    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription;
}

impl Source for ChangeNotifier {
    fn is_same(&self, other: &Self) -> bool {
        Self::is_same(self, other)
    }

    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        let node = node.clone();
        self.listen(std::rc::Rc::new(move || {
            // A node that left the tree refuses the mark, and shows nothing.
            let _ = node.request_update(impact);
        }))
    }
}

/// A listened object in a field of a configuration.
///
/// The field is a `Watched<S>`, an `Option` or a `Vec` of them. While the node is mounted, a
/// change the source tells of marks what the field's `#[affects(..)]` names, and so does an update
/// that brings another source. A source that stays keeps its subscription.
///
/// A clone listens to nothing until it is mounted itself.
///
/// ```
/// use flui_foundation::{ChangeNotifier, inspect::Inspect};
/// use flui_rendering::layout::{Hooks, Render, RenderConfig, Through, Watched};
///
/// /// Paints its child again whenever one of `sources` tells of a change.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderRepainted {
///     #[affects(paint)]
///     #[inspect(skip)]
///     sources: Vec<Watched<ChangeNotifier>>,
/// }
///
/// impl Render for RenderRepainted {
///     type Children = Through;
/// }
/// ```
pub struct Watched<S> {
    source: S,
    subscription: Option<Subscription>,
}

impl<S: Source> Watched<S> {
    /// `source`, to be listened to from the mount of its configuration on.
    #[must_use]
    pub const fn new(source: S) -> Self {
        Self {
            source,
            subscription: None,
        }
    }

    /// The listened object.
    #[must_use]
    pub const fn source(&self) -> &S {
        &self.source
    }
}

impl<S: Source> From<S> for Watched<S> {
    fn from(source: S) -> Self {
        Self::new(source)
    }
}

impl<S: Source + Clone> Clone for Watched<S> {
    fn clone(&self) -> Self {
        Self::new(self.source.clone())
    }
}

impl<S: fmt::Debug> fmt::Debug for Watched<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Watched")
            .field("source", &self.source)
            .field("listening", &self.subscription.is_some())
            .finish()
    }
}

/// The type of a field that holds [`Watched`] sources.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a field of watched sources",
    note = "a `Watched` stands in a configuration by itself, in an `Option` or in a `Vec`"
)]
#[doc(hidden)]
pub trait Watches {
    /// Hands the subscriptions of the sources that stay over to `next`, and answers whether
    /// `next` lists other sources. Where it does not, both are left as they are.
    fn hand_over(&mut self, next: &mut Self) -> bool
    where
        Self: Sized;

    /// Listens to each source that is not listened to yet.
    fn listen(&mut self, node: &LocalRenderInvalidationHandle, impact: RenderUpdateImpact);

    /// Ends each subscription.
    fn silence(&mut self, failure: &mut FirstPanic);
}

fn hand_over<S: Source>(shown: &mut [Watched<S>], next: &mut [Watched<S>]) -> bool {
    if shown.len() == next.len()
        && shown
            .iter()
            .zip(next.iter())
            .all(|(shown, next)| shown.source.is_same(&next.source))
    {
        return false;
    }
    for next in next {
        // One listed twice is listened to twice: each subscription is handed over once.
        next.subscription = shown
            .iter_mut()
            .filter(|shown| shown.subscription.is_some())
            .find(|shown| shown.source.is_same(&next.source))
            .and_then(|shown| shown.subscription.take());
    }
    true
}

fn listen<S: Source>(
    watched: &mut [Watched<S>],
    node: &LocalRenderInvalidationHandle,
    impact: RenderUpdateImpact,
) {
    for watched in watched {
        if watched.subscription.is_none() {
            watched.subscription = Some(watched.source.mark_on_change(node, impact));
        }
    }
}

fn silence<S>(watched: &mut [Watched<S>], failure: &mut FirstPanic) {
    for watched in watched {
        if let Some(subscription) = watched.subscription.take() {
            failure.contain(|| subscription.detach());
        }
    }
}

macro_rules! watches {
    ($($field:ty: $sources:path;)+) => {$(
        impl<S: Source> Watches for $field {
            fn hand_over(&mut self, next: &mut Self) -> bool {
                hand_over($sources(self), $sources(next))
            }

            fn listen(&mut self, node: &LocalRenderInvalidationHandle, impact: RenderUpdateImpact) {
                listen($sources(self), node, impact);
            }

            fn silence(&mut self, failure: &mut FirstPanic) {
                silence($sources(self), failure);
            }
        }
    )+};
}

watches! {
    Watched<S>: std::slice::from_mut;
    Option<Watched<S>>: Option::as_mut_slice;
    Vec<Watched<S>>: Vec::as_mut_slice;
}
