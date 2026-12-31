//! An application's callback, as a widget keeps it.
//!
//! A widget that takes an `on_*` callback keeps it in a [`Handler`], which remembers the line that
//! gave it, and calls it through [`Handler::enter`], which says in the development agent's trail
//! that it runs (ADR-0496 §1). [`event_callback`], [`value_callback`] and [`ref_callback`] do both
//! for the three common shapes and report the outcome (ADR-0086).
//!
//! The builder method that takes the callback is `#[track_caller]`: without it the line kept is the
//! builder's own.

use std::any::type_name;
use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;

use crate::{EventContext, EventOutcome};

/// A stored event callback that receives nothing else: a press, a tap.
pub type EventCallback = Rc<dyn Fn(&mut EventContext<'_>)>;

/// A stored event callback that also receives a value: gesture details, a toggle's next state.
pub type ValueCallback<T> = Rc<dyn Fn(&mut EventContext<'_>, T)>;

/// A stored event callback that also receives a borrowed value: a field's text.
pub type RefCallback<T> = Rc<dyn Fn(&mut EventContext<'_>, &T)>;

/// A callback of any shape, with the line that gave it to the widget.
///
/// ```
/// use flui_view::handler::Handler;
/// use flui_view::{EventContext, EventOutcome};
///
/// struct Dial {
///     on_turn: Option<Box<dyn Fn(&mut EventContext<'_>, f64, bool)>>,
/// }
///
/// impl Dial {
///     #[track_caller]
///     pub fn on_turn<R: EventOutcome>(
///         mut self,
///         callback: impl Fn(&mut EventContext<'_>, f64, bool) -> R + 'static,
///     ) -> Self {
///         let handler = Handler::new(callback);
///         self.on_turn = Some(Box::new(move |ctx, by, is_last| {
///             handler.enter(ctx)(ctx, by, is_last).report();
///         }));
///         self
///     }
/// }
/// ```
pub struct Handler<F> {
    callback: F,
    site: CreationSite,
}

impl<F> Handler<F> {
    /// `callback`, given to a widget by the caller.
    #[must_use]
    #[track_caller]
    pub fn new(callback: F) -> Self {
        let site = CreationSite::here();
        #[cfg(any(test, feature = "testing"))]
        assert_line_is_the_callbacks::<F>(site);
        Self { callback, site }
    }

    /// The callback, for a call made now with `ctx`: the trail of `ctx`'s window says it runs.
    #[must_use = "the trail says the callback runs"]
    pub fn enter(&self, ctx: &EventContext<'_>) -> &F {
        ctx.enter_handler(self.site, type_name::<F>());
        &self.callback
    }

    /// [`Self::enter`] for a callback that is called once.
    #[must_use = "the trail says the callback runs"]
    pub fn enter_once(self, ctx: &EventContext<'_>) -> F {
        let _: &F = self.enter(ctx);
        self.callback
    }
}

impl<F> fmt::Debug for Handler<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handler")
            .field("callback", &type_name::<F>())
            .field("site", &self.site)
            .finish()
    }
}

/// Fails the test that gives a builder a callback of its own and is told the builder's line: the
/// builder lacks `#[track_caller]`.
#[cfg(any(test, feature = "testing"))]
fn assert_line_is_the_callbacks<F>(site: CreationSite) {
    use flui_foundation::trail::{Place, is_framework_type};

    let Some(place) = Place::of(site) else { return };
    let callback = type_name::<F>();
    // An example in the documentation is an application written in the
    // framework's own file: rustdoc names its crate one of these.
    let is_example = ["rust_out::", "doctest_"]
        .iter()
        .any(|krate| callback.starts_with(krate));
    assert!(
        is_framework_type(callback) || is_example || !place.is_framework(),
        "BUG: the builder at {place} takes the callback {callback} without `#[track_caller]`, so \
         the development agent is told this line and not the application's",
    );
}

/// Keeps a callback that receives nothing else. A write it was refused is reported where the
/// event is delivered.
#[track_caller]
pub fn event_callback<F, R>(callback: F) -> EventCallback
where
    F: Fn(&mut EventContext<'_>) -> R + 'static,
    R: EventOutcome,
{
    let handler = Handler::new(callback);
    Rc::new(move |ctx: &mut EventContext<'_>| {
        handler.enter(ctx)(ctx).report();
    })
}

/// [`event_callback`] for a callback that also receives a value.
#[track_caller]
pub fn value_callback<T, F, R>(callback: F) -> ValueCallback<T>
where
    T: 'static,
    F: Fn(&mut EventContext<'_>, T) -> R + 'static,
    R: EventOutcome,
{
    let handler = Handler::new(callback);
    Rc::new(move |ctx: &mut EventContext<'_>, value: T| {
        handler.enter(ctx)(ctx, value).report();
    })
}

/// [`event_callback`] for a callback that also receives a borrowed value.
#[track_caller]
pub fn ref_callback<T, F, R>(callback: F) -> RefCallback<T>
where
    T: ?Sized + 'static,
    F: for<'a> Fn(&mut EventContext<'_>, &'a T) -> R + 'static,
    R: EventOutcome,
{
    let handler = Handler::new(callback);
    Rc::new(move |ctx: &mut EventContext<'_>, value: &T| {
        handler.enter(ctx)(ctx, value).report();
    })
}
