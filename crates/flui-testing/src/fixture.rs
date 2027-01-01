//! Views a test writes into the tree it mounts, so what the tester adds is what the test reads
//! (ADR-0400 §4): a [`Tester`](crate::scenario::Tester) wraps its root in nothing that lays out,
//! paints or publishes semantics.
//!
//! - [`Constrain`]: lays its child out under the box constraints the test names.
//! - [`SharedSignal`]: a test-owned value held in a signal its reading view creates.
//! - [`SignalProbe`]: a root that owns the signals an event callback writes, and records what it
//!   read of them.

mod shared_signal;
mod signal_probe;

pub use shared_signal::SharedSignal;
pub use signal_probe::{ProbeRoot, ProbeRootState, ProbeSignals, SignalProbe};

use flui_foundation::geometry::Size;
use flui_painting::Alignment;
use flui_rendering::constraints::BoxConstraints;
use flui_view::prelude::StatelessView;
use flui_view::{BuildContext, Child, IntoView};
use flui_widgets::{ConstrainedBox, UnconstrainedBox};

/// Lays its child out under exactly the [`BoxConstraints`] it names, whatever the window's, and
/// places it at its own top-left corner.
///
/// A mounted root gets the window's tight constraints; a test of how a view sizes itself under a
/// loose box, or under a size the window is not, writes this view around it. It is an
/// [`UnconstrainedBox`] over a [`ConstrainedBox`], so the child's constraints are the named ones
/// even where they exceed the window, and `Constrain` itself fills the window. The counterpart
/// in Flutter 3.50.1 is the `UnconstrainedBox(child: ConstrainedBox(…))` a `flutter_test`
/// author pumps.
///
/// ```
/// use flui_foundation::geometry::Size;
/// use flui_testing::fixture::Constrain;
/// use flui_testing::scenario::Tester;
/// use flui_widgets::SizedBox;
///
/// let t = Tester::mount(Constrain::loose(Size::new(300.0, 200.0)).child(SizedBox::new(40.0, 30.0)));
/// t.finish();
/// ```
#[derive(Clone, Debug, StatelessView)]
pub struct Constrain {
    constraints: BoxConstraints,
    child: Child,
}

impl Constrain {
    /// Lay the child out under `constraints`.
    #[must_use]
    pub fn new(constraints: BoxConstraints) -> Self {
        Self {
            constraints,
            child: Child::empty(),
        }
    }

    /// Lay the child out at exactly `size` ([`BoxConstraints::tight`]).
    #[must_use]
    pub fn tight(size: Size) -> Self {
        Self::new(BoxConstraints::tight(size))
    }

    /// Lay the child out at any size up to `size` ([`BoxConstraints::loose`]).
    #[must_use]
    pub fn loose(size: Size) -> Self {
        Self::new(BoxConstraints::loose(size))
    }

    /// Set the child laid out under the constraints.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl StatelessView for Constrain {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let constrained = ConstrainedBox::new(self.constraints);
        let constrained = match self.child.clone().into_inner() {
            Some(child) => constrained.child(child),
            None => constrained,
        };
        UnconstrainedBox::new()
            .alignment(Alignment::TOP_LEFT)
            .child(constrained)
    }
}
