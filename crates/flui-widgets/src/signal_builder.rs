//! [`SignalBuilder`]: a part of a view that is rebuilt alone when a signal it reads changes.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::prelude::{BuildContext, StatelessView};
use flui_view::{BoxedView, IntoView, ViewExt};

/// What [`SignalBuilder::new`] keeps of its closure: shared, since a view is cloned.
type PartBuilder = Rc<dyn Fn(&dyn BuildContext) -> BoxedView>;

/// Builds its child in an element of its own, so a signal read through the `ctx` it hands
/// `builder` rebuilds this child and nothing around it.
///
/// A signal read in the `build` of a page rebuilds the page. Moving the read into a
/// `SignalBuilder` around the text or the colour that shows it leaves the page alone, with no
/// view type to declare. Read through the closure's own `ctx`: the page's `ctx` would
/// subscribe the page again.
///
/// ```
/// use flui_view::{Signal, SignalWriteExt};
/// use flui_widgets::SignalBuilder;
/// use flui_widgets::prelude::*;
///
/// fn counter(count: Signal<u32>) -> impl IntoView {
///     Column::new((
///         Text::new("A long page that is built once"),
///         SignalBuilder::new(move |ctx| Text::new(count.get(ctx).to_string())),
///     ))
/// }
/// ```
///
/// A rebuild of the view around it brings a new closure and builds the child again. A view type
/// of its own, whose fields are compared, is the better form where that happens often.
#[derive(Clone, StatelessView)]
pub struct SignalBuilder {
    builder: PartBuilder,
    #[view(site)]
    site: CreationSite,
}

impl SignalBuilder {
    /// Builds what `builder` returns, again each time a signal it read through `ctx` changes.
    #[must_use]
    #[track_caller]
    pub fn new<V: IntoView>(builder: impl Fn(&dyn BuildContext) -> V + 'static) -> Self {
        Self {
            builder: Rc::new(move |ctx| builder(ctx).into_view().boxed()),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for SignalBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignalBuilder").finish_non_exhaustive()
    }
}

impl StatelessView for SignalBuilder {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        (self.builder)(ctx)
    }
}
