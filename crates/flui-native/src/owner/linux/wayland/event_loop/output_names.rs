//! An output by its global's name, and the outputs the compositor announces now.

use std::cell::RefCell;
use std::rc::Rc;

use wayland_client::protocol::wl_output::WlOutput;

/// An output by its global's name, which the compositor numbers alike for
/// every client: what a surface's `enter` names, and what the display
/// source keys an output by. Public where it is defined, as the testing
/// kit names it, and nameable only through it outside the crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OutputName(u32);

impl OutputName {
    /// The output whose global is `name`.
    pub(crate) const fn new(name: u32) -> Self {
        Self(name)
    }

    /// The global's name.
    pub(crate) const fn get(self) -> u32 {
        self.0
    }
}

/// The outputs the compositor announces now, which the registry keeps
/// current on the owner thread: an output removed while a surface was on
/// it sends that surface no `leave`.
#[derive(Clone, Default)]
pub(crate) struct LiveOutputs(Rc<RefCell<Vec<(OutputName, WlOutput)>>>);

impl LiveOutputs {
    /// Whether `output` is still announced.
    pub(crate) fn contains(&self, output: OutputName) -> bool {
        self.0.borrow().iter().any(|(name, _)| *name == output)
    }

    /// The loop's binding of `output`, while it is announced: what a window
    /// names an output by to the compositor.
    pub(crate) fn proxy(&self, output: OutputName) -> Option<WlOutput> {
        (self.0.borrow().iter())
            .find(|(name, _)| *name == output)
            .map(|(_, proxy)| proxy.clone())
    }

    /// How many are announced now.
    pub(super) fn len(&self) -> usize {
        self.0.borrow().len()
    }

    /// Every output announced now.
    pub(crate) fn names(&self) -> Vec<OutputName> {
        self.0.borrow().iter().map(|(name, _)| *name).collect()
    }

    /// Keep `proxy`, the loop's binding of an `output` it held none of.
    pub(super) fn add(&self, output: OutputName, proxy: WlOutput) {
        self.0.borrow_mut().push((output, proxy));
    }

    /// Forget `output`, and answer its binding, which the caller releases.
    pub(super) fn remove(&self, output: OutputName) -> Option<WlOutput> {
        let mut live = self.0.borrow_mut();
        let index = live.iter().position(|(name, _)| *name == output)?;
        Some(live.remove(index).1)
    }
}
