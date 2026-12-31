//! The names of the engine's steps, each kept once: they are few, and an app tells them again with
//! every frame.

use std::sync::Arc;

use rustc_hash::FxHashSet;

/// The most memory the names take, beside what the set of them does.
const NAME_BYTES: usize = 8 * 1024 * 1024;

/// What a step is called whose name there was no room for.
const UNNAMED: &str = "a step whose name was not kept";

/// Every name told so far, up to [`NAME_BYTES`] of them.
#[derive(Debug, Clone, Default)]
pub(super) struct StepNames {
    known: FxHashSet<Arc<str>>,
    bytes: usize,
}

impl StepNames {
    /// `name` as it is kept, or [`UNNAMED`].
    pub(super) fn keep(&mut self, name: &str) -> Arc<str> {
        if let Some(known) = self.known.get(name) {
            return Arc::clone(known);
        }
        // An entry of the set takes about as much as the reference and the counts beside the text.
        let bytes = self.bytes + name.len() + 2 * size_of::<Arc<str>>();
        if bytes > NAME_BYTES && name != UNNAMED {
            return self.keep(UNNAMED);
        }
        self.bytes = bytes;
        let name: Arc<str> = name.into();
        self.known.insert(Arc::clone(&name));
        name
    }
}
