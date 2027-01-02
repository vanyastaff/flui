//! Objects a configuration listens to while its node is mounted.

use std::fmt;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ChangeNotifier, Subscription};
use flui_layer::TrackTime;
use flui_painting::LiveValue;

use super::Sampling;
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

/// A value read from its source at paint: `#[affects(paint)]` repaints the node at each commit of
/// the source, and the node's paint reads [`LiveValue::get`].
impl<T: 'static> Source for LiveValue<T> {
    fn is_same(&self, other: &Self) -> bool {
        self.reads_alike(other)
    }

    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        let node = node.clone();
        self.listenable().listen(std::rc::Rc::new(move || {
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

/// A field that listens, with what a change it hears of marks, as `#[derive(RenderConfig)]` writes
/// it.
#[doc(hidden)]
pub trait Watches {
    /// Listens to each source that is not listened to yet, for `node`, and answers what a value
    /// read by that marks.
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact;

    /// Ends each subscription.
    fn silence(&mut self, failure: &mut FirstPanic);

    /// Reads the source again, and answers what a changed value marks. A field without a value has
    /// nothing to read.
    fn sample(&mut self, _sampling: &mut Sampling) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    /// Leaves out the track that has been drawn to its end at `at`, and answers what that marks.
    fn settle(&mut self, _at: TrackTime, _sampling: &mut Sampling) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }
}

/// The type of a field that holds [`Watched`] sources.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a field of watched sources",
    note = "a `Watched` stands in a configuration by itself, in an `Option` or in a `Vec`"
)]
#[doc(hidden)]
pub trait HoldsWatched: Sized {
    type Source: Source;

    fn watched(&mut self) -> &mut [Watched<Self::Source>];

    /// Hands the subscriptions of the sources that stay over to `next`, and answers whether
    /// `next` lists other sources. Where it does not, both are left as they are.
    fn hand_over(&mut self, next: &mut Self) -> bool {
        let (shown, next) = (self.watched(), next.watched());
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

    /// The field, a change of whose sources marks `impact`.
    fn marking(&mut self, impact: RenderUpdateImpact) -> Marking<'_, Self::Source> {
        Marking {
            watched: self.watched(),
            impact,
        }
    }
}

impl<S: Source> HoldsWatched for Watched<S> {
    type Source = S;

    fn watched(&mut self) -> &mut [Watched<S>] {
        std::slice::from_mut(self)
    }
}

impl<S: Source> HoldsWatched for Option<Watched<S>> {
    type Source = S;

    fn watched(&mut self) -> &mut [Watched<S>] {
        self.as_mut_slice()
    }
}

impl<S: Source> HoldsWatched for Option<Box<Watched<S>>> {
    type Source = S;

    fn watched(&mut self) -> &mut [Watched<S>] {
        match self.as_deref_mut() {
            Some(watched) => std::slice::from_mut(watched),
            None => &mut [],
        }
    }
}

impl<S: Source> HoldsWatched for Vec<Watched<S>> {
    type Source = S;

    fn watched(&mut self) -> &mut [Watched<S>] {
        self
    }
}

/// The [`Watched`] sources of a field, with what a change of them marks.
#[doc(hidden)]
#[expect(
    missing_debug_implementations,
    reason = "lives for one expression of a derive"
)]
pub struct Marking<'a, S> {
    watched: &'a mut [Watched<S>],
    impact: RenderUpdateImpact,
}

impl<S: Source> Watches for Marking<'_, S> {
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        let mut failure = FirstPanic::new();
        for watched in &mut *self.watched {
            if watched.subscription.is_none() {
                let source = &watched.source;
                watched.subscription = failure.contain(|| source.mark_on_change(node, self.impact));
            }
        }
        failure.resume();
        RenderUpdateImpact::NONE
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        for watched in &mut *self.watched {
            if let Some(subscription) = watched.subscription.take() {
                failure.contain(|| subscription.detach());
            }
        }
    }
}
