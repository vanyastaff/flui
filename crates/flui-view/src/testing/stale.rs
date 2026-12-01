//! A view that keeps a result past its input on purpose, for a test that holds a tree to its
//! recomputation (ADR-0406 §3): what it builds plants one of this layer's defects that a
//! reassemble repairs, so a recomputation that does not name it at its seam is the defect of the
//! recomputation.

use std::fmt;
use std::rc::Rc;

use crate::{BoxedView, BuildContext, StatelessView};

/// A view whose `build` reads what it does not depend on: the test changes what `read` returns
/// without telling the framework, so no rebuild follows until something rebuilds the element
/// for another reason, a reassemble among them.
///
/// What `read` builds says which seam the stale result reaches: another kind of view parts the
/// `Build` record (a `build` that is not a function of its inputs), the same kind with another
/// value parts `Configuration` (an element that did not rebuild when what it reads changed).
#[derive(Clone, StatelessView)]
pub struct UnheardRead {
    read: Rc<dyn Fn() -> BoxedView>,
}

impl UnheardRead {
    /// A view that builds what `read` returns, reading it without a dependency.
    pub fn new(read: impl Fn() -> BoxedView + 'static) -> Self {
        Self {
            read: Rc::new(read),
        }
    }
}

impl fmt::Debug for UnheardRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnheardRead").finish_non_exhaustive()
    }
}

impl StatelessView for UnheardRead {
    fn build(&self, _ctx: &dyn BuildContext) -> impl crate::IntoView {
        (self.read)()
    }
}
