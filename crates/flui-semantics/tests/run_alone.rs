//! The door of an accessibility action is of `flui-runtime`, above this crate: its tests run what an owner
//! resolved with no presentation around it.

use flui_protocol::arguments::WrongArguments;

use super::{ActionOutcome, SemanticsActionInvocation};

pub(crate) trait RunAlone {
    /// Runs the handler, which tells no tap region of the activation.
    fn run_alone(self) -> Result<ActionOutcome, WrongArguments>;
}

impl RunAlone for SemanticsActionInvocation {
    fn run_alone(self) -> Result<ActionOutcome, WrongArguments> {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0424: a test below the runtime has no presentation to dispatch through"
        )]
        self.invoke()
    }
}
