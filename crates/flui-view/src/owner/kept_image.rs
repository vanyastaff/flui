//! The image a development build's tree adopts into between reassembles (ADR-0394 §2).

use std::fmt;
use std::rc::Rc;

use crate::dev_reload::{Adoptions, ImageCode};

/// The code of the image of the UI runtime's version, as the last reassemble to a version was
/// lent it, and what the tree did since with each element it found behind as it updated or
/// mounted one.
///
/// A reassemble adopts the tree it marks; this is how an element found behind after that pass
/// is adopted too: one a retained closure of an earlier image built, a kept-alive or lazily built
/// child, a presentation that builds later.
#[derive(Default)]
pub(crate) struct KeptImage {
    /// `None` until a reassemble to a version lends one, and in a build without `reload`.
    pub(crate) image: Option<Rc<dyn ImageCode>>,
    /// What was done with the elements found behind since the last drain.
    pub(crate) adoptions: Adoptions,
    /// The image a later one replaced, until the binding that holds the owner drops it outside
    /// its borrow: its `Drop` is the loader's code.
    pub(crate) retired: Vec<Rc<dyn ImageCode>>,
}

impl fmt::Debug for KeptImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeptImage")
            .field("image", &self.image.is_some())
            .field("adoptions", &self.adoptions)
            .field("retired", &self.retired.len())
            .finish()
    }
}

impl super::BuildOwner {
    /// Keep `image` from now on; the one it replaces is retired, for
    /// [`take_retired_images`](Self::take_retired_images).
    pub(crate) fn replace_kept_image(&mut self, image: Option<Rc<dyn ImageCode>>) {
        if let Some(replaced) = std::mem::replace(&mut self.kept_image.image, image) {
            self.kept_image.retired.push(replaced);
        }
    }

    /// The image this owner keeps, for a presentation installed beside it.
    pub(crate) fn kept_image(&self) -> Option<Rc<dyn ImageCode>> {
        self.kept_image.image.clone()
    }

    /// The images a later one replaced, taken, for their caller to drop with no borrow held.
    pub(crate) fn take_retired_images(&mut self) -> Vec<Rc<dyn ImageCode>> {
        std::mem::take(&mut self.kept_image.retired)
    }
}
